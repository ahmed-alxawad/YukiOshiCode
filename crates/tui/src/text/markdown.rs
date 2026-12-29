//! Markdown to styled lines, drawn the way OpenTUI's `<markdown>` draws
//! them with concealed markers: no `#`, backticks or fences, links shown as
//! `text (url)`, bullets kept, task boxes as `☐` and `☑`, quotes behind a bar,
//! and tables in a grid.
//!
//! Parsing uses pulldown-cmark. Blocks are read into a small tree first, so
//! that layout can wrap text to the width of its container.

use std::borrow::Cow;
use std::iter::Peekable;

use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd,
};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::color::Rgba;
use crate::text::highlight;
use crate::text::table;
use crate::text::wrap::wrap_spans;
use crate::theme::{CodeColors, MarkdownColors};
use crate::width::string_width;

/// The colours one markdown view uses.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MarkdownPalette {
    pub markdown: MarkdownColors,
    pub border: Rgba,
    /// The colours of highlighted code.
    pub code: CodeColors,
}

/// The parts of a document, read before layout.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Block {
    Paragraph(Vec<Piece>),
    /// `first` marks a level-one heading, which is also underlined.
    Heading {
        pieces: Vec<Piece>,
        first: bool,
    },
    Quote(Vec<Block>),
    List(List),
    Code {
        language: String,
        text: String,
    },
    Rule,
    Table(Table),
    Html(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct List {
    pub start: Option<u64>,
    pub loose: bool,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Table {
    pub alignments: Vec<Alignment>,
    pub rows: Vec<Vec<Vec<Piece>>>,
}

/// A run of text with the role that gives it a colour.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Piece {
    pub text: String,
    pub role: Role,
    pub modifiers: Modifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Text,
    Heading,
    Emphasis,
    Strong,
    Code,
    LinkText,
    Link,
    Image,
}

pub(crate) type Events<'a> = Peekable<Parser<'a>>;

/// Marks a soft line break in the text. Layout turns it into a space, or
/// into a new line inside quotes and list items, where OpenTUI keeps lines apart.
const SOFT_BREAK: &str = "\u{0}";

/// Renders markdown source to lines that fit `width` cells.
pub fn render(source: &str, width: usize, palette: &MarkdownPalette) -> Vec<Line<'static>> {
    let mut events = Parser::new_ext(source, options()).peekable();
    let blocks = read_blocks(&mut events, |_| false);
    let mut lines = Vec::new();
    layout_blocks(&blocks, width.max(1), palette, Context::TOP, &mut lines);
    lines
}

pub(crate) fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// Reads blocks until an end tag accepted by `is_stop` (which is consumed),
/// or until the input ends.
pub(crate) fn read_blocks(
    events: &mut Events<'_>,
    is_stop: impl Fn(&TagEnd) -> bool,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    loop {
        match events.next() {
            Some(Event::End(end)) if is_stop(&end) => break,
            Some(event) => blocks.extend(read_block(events, event)),
            None => break,
        }
    }
    blocks
}

/// Reads one block that starts with `event`. Events that start no block yield nothing.
fn read_block(events: &mut Events<'_>, event: Event<'_>) -> Vec<Block> {
    match event {
        Event::Start(Tag::Paragraph) => {
            vec![Block::Paragraph(read_inlines(events, |end| matches!(end, TagEnd::Paragraph)))]
        }
        Event::Start(Tag::Heading { level, .. }) => {
            vec![Block::Heading {
                pieces: read_inlines(events, |end| matches!(end, TagEnd::Heading(_))),
                first: level == HeadingLevel::H1,
            }]
        }
        Event::Start(Tag::BlockQuote(_)) => {
            vec![Block::Quote(read_blocks(events, |end| matches!(end, TagEnd::BlockQuote(_))))]
        }
        Event::Start(Tag::List(start)) => vec![Block::List(read_list(events, start))],
        Event::Start(Tag::CodeBlock(kind)) => vec![read_code(events, kind)],
        Event::Start(Tag::Table(alignments)) => vec![Block::Table(read_table(events, alignments))],
        Event::Start(Tag::HtmlBlock) => {
            vec![Block::Html(read_plain(events, |end| matches!(end, TagEnd::HtmlBlock)))]
        }
        Event::Rule => vec![Block::Rule],
        Event::Start(_) | Event::End(_) => Vec::new(),
        inline => vec![Block::Paragraph(read_tight_inlines(events, inline))],
    }
}

fn read_list(events: &mut Events<'_>, start: Option<u64>) -> List {
    let mut items = Vec::new();
    let mut loose = false;
    while let Some(event) = events.next() {
        match event {
            Event::End(TagEnd::List(_)) => break,
            Event::Start(Tag::Item) => {
                let (item, item_loose) = read_item(events);
                loose |= item_loose;
                items.push(item);
            }
            _ => {}
        }
    }
    List { start, loose, items }
}

/// Reads one list item. Returns whether the item has paragraph tags, which
/// marks a loose list.
fn read_item(events: &mut Events<'_>) -> (Item, bool) {
    let mut task = None;
    let mut loose = false;
    let mut blocks = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::End(TagEnd::Item) => break,
            Event::TaskListMarker(checked) => task = Some(checked),
            Event::Start(Tag::Paragraph) => {
                loose = true;
                blocks.push(Block::Paragraph(read_inlines(events, |end| {
                    matches!(end, TagEnd::Paragraph)
                })));
            }
            other => blocks.extend(read_block(events, other)),
        }
    }
    (Item { task, blocks }, loose)
}

/// Inline text of a tight list item, which has no paragraph tags. It ends
/// before the next block tag or the end of the item.
fn read_tight_inlines(events: &mut Events<'_>, first: Event<'_>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    push_inline(&mut pieces, first, events);
    while let Some(event) = events.next_if(|next| !is_block_boundary(next)) {
        push_inline(&mut pieces, event, events);
    }
    pieces
}

fn is_block_boundary(event: &Event<'_>) -> bool {
    matches!(event, Event::End(_) | Event::Start(Tag::Paragraph | Tag::List(_)))
}

fn read_inlines(events: &mut Events<'_>, is_stop: impl Fn(&TagEnd) -> bool) -> Vec<Piece> {
    let mut pieces = Vec::new();
    loop {
        match events.next() {
            Some(Event::End(end)) if is_stop(&end) => break,
            Some(event) => push_inline(&mut pieces, event, events),
            None => break,
        }
    }
    pieces
}

/// Adds one inline event to `pieces`. Emphasis, strong, links and images read
/// their children from `events` themselves.
fn push_inline(pieces: &mut Vec<Piece>, event: Event<'_>, events: &mut Events<'_>) {
    match event {
        Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
            pieces.push(piece(text.as_ref(), Role::Text, Modifier::empty()));
        }
        Event::Code(text) => pieces.push(piece(text.as_ref(), Role::Code, Modifier::empty())),
        Event::SoftBreak => pieces.push(piece(SOFT_BREAK, Role::Text, Modifier::empty())),
        Event::HardBreak => pieces.push(piece("\n", Role::Text, Modifier::empty())),
        Event::Start(Tag::Emphasis) => {
            let children = read_inlines(events, |end| matches!(end, TagEnd::Emphasis));
            pieces.extend(with_role(children, Role::Emphasis, Modifier::ITALIC));
        }
        Event::Start(Tag::Strong) => {
            let children = read_inlines(events, |end| matches!(end, TagEnd::Strong));
            pieces.extend(with_role(children, Role::Strong, Modifier::BOLD));
        }
        Event::Start(Tag::Strikethrough) => {
            let children = read_inlines(events, |end| matches!(end, TagEnd::Strikethrough));
            pieces.extend(children.into_iter().map(|mut p| {
                p.modifiers |= Modifier::CROSSED_OUT;
                p
            }));
        }
        Event::Start(Tag::Link { link_type, dest_url, .. }) => {
            let label = read_inlines(events, |end| matches!(end, TagEnd::Link));
            let shown: String = label.iter().map(|p| p.text.as_str()).collect();
            pieces.extend(with_role(label, Role::LinkText, Modifier::UNDERLINED));
            let autolink = matches!(link_type, LinkType::Autolink | LinkType::Email);
            if !autolink && shown != dest_url.as_ref() {
                pieces.push(piece(&format!(" ({dest_url})"), Role::Link, Modifier::empty()));
            }
        }
        Event::Start(Tag::Image { .. }) => {
            let alt = read_inlines(events, |end| matches!(end, TagEnd::Image));
            pieces.extend(with_role(alt, Role::Image, Modifier::empty()));
        }
        _ => {}
    }
}

fn with_role(pieces: Vec<Piece>, role: Role, modifiers: Modifier) -> impl Iterator<Item = Piece> {
    pieces.into_iter().map(move |mut piece| {
        piece.role = role;
        piece.modifiers |= modifiers;
        piece
    })
}

fn piece(text: &str, role: Role, modifiers: Modifier) -> Piece {
    Piece { text: text.to_owned(), role, modifiers }
}

fn read_code(events: &mut Events<'_>, kind: CodeBlockKind<'_>) -> Block {
    let language = match kind {
        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_owned(),
        CodeBlockKind::Indented => String::new(),
    };
    Block::Code { language, text: read_plain(events, |end| matches!(end, TagEnd::CodeBlock)) }
}

/// Collects the text of a block that is shown as it is written.
fn read_plain(events: &mut Events<'_>, is_stop: impl Fn(&TagEnd) -> bool) -> String {
    let mut text = String::new();
    for event in events.by_ref() {
        match event {
            Event::End(end) if is_stop(&end) => break,
            Event::Text(part) | Event::Html(part) => text.push_str(part.as_ref()),
            _ => {}
        }
    }
    text
}

fn read_table(events: &mut Events<'_>, alignments: Vec<Alignment>) -> Table {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::End(TagEnd::Table) => break,
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
            Event::Start(Tag::TableCell) => {
                row.push(read_inlines(events, |end| matches!(end, TagEnd::TableCell)))
            }
            _ => {}
        }
    }
    Table { alignments, rows }
}

/// Where a block sits: whether blocks around it are separated by a blank
/// line, and whether soft line breaks start new lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Context {
    pub separate: bool,
    pub nested: bool,
    /// Under a quote, whose style text without its own colour takes.
    pub quoted: bool,
}

impl Context {
    pub(crate) const TOP: Context = Context { separate: true, nested: false, quoted: false };
    const NESTED: Context = Context { separate: false, nested: true, quoted: false };
    const NESTED_LOOSE: Context = Context { separate: true, nested: true, quoted: false };
}

/// Lays out blocks. Blocks are separated by a blank line when the context says so.
pub(crate) fn layout_blocks(
    blocks: &[Block],
    width: usize,
    palette: &MarkdownPalette,
    context: Context,
    out: &mut Vec<Line<'static>>,
) {
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 && context.separate {
            out.push(Line::default());
        }
        layout_block(block, width, palette, context, out);
    }
}

fn layout_block(
    block: &Block,
    width: usize,
    palette: &MarkdownPalette,
    context: Context,
    out: &mut Vec<Line<'static>>,
) {
    match block {
        Block::Paragraph(pieces) => out.extend(wrap_pieces(pieces, width, palette, None, context)),
        Block::Heading { pieces, first } => {
            let mut modifiers = Modifier::BOLD;
            modifiers.set(Modifier::UNDERLINED, *first);
            let role = Some((Role::Heading, modifiers));
            out.extend(wrap_pieces(pieces, width, palette, role, context));
        }
        Block::Quote(children) => layout_quote(children, width, palette, out),
        Block::List(list) => layout_list(list, width, palette, context.quoted, out),
        Block::Code { language, text } => layout_code(language, text, width, palette, out),
        Block::Rule => {
            out.push(Line::styled("─".repeat(width), style(palette.markdown.horizontal_rule)))
        }
        Block::Table(table) => table::layout(table, width, palette, out),
        Block::Html(text) => out.extend(
            text.lines().map(|line| Line::styled(line.to_owned(), style(palette.markdown.text))),
        ),
    }
}

fn layout_quote(
    children: &[Block],
    width: usize,
    palette: &MarkdownPalette,
    out: &mut Vec<Line<'static>>,
) {
    let mut inner = Vec::new();
    layout_blocks(
        children,
        width.saturating_sub(2).max(1),
        palette,
        Context { quoted: true, ..Context::NESTED_LOOSE },
        &mut inner,
    );
    let bar = Span::styled("│ ", style(palette.code.text));
    out.extend(inner.into_iter().map(|line| with_prefix(vec![bar.clone()], line)));
}

fn layout_list(
    list: &List,
    width: usize,
    palette: &MarkdownPalette,
    quoted: bool,
    out: &mut Vec<Line<'static>>,
) {
    for (index, item) in list.items.iter().enumerate() {
        if index > 0 && list.loose {
            out.push(Line::default());
        }
        let mut lead = vec![bullet(list.start, index, palette)];
        if let Some(checked) = item.task {
            lead.push(task_box(checked, palette));
        }
        let indent: usize = lead.iter().map(|span| string_width(span.content.as_ref())).sum();
        let mut inner = Vec::new();
        let around = if list.loose { Context::NESTED_LOOSE } else { Context::NESTED };
        let separate = Context { quoted, ..around };
        layout_blocks(
            &item.blocks,
            width.saturating_sub(indent).max(1),
            palette,
            separate,
            &mut inner,
        );
        if inner.is_empty() {
            out.push(Line::from(lead));
            continue;
        }
        let rest = vec![Span::raw(" ".repeat(indent))];
        for (line_index, line) in inner.into_iter().enumerate() {
            let prefix = if line_index == 0 { lead.clone() } else { rest.clone() };
            out.push(with_prefix(prefix, line));
        }
    }
}

fn bullet(start: Option<u64>, index: usize, palette: &MarkdownPalette) -> Span<'static> {
    match start {
        Some(first) => Span::styled(
            format!("{}. ", first + index as u64),
            style(palette.markdown.list_enumeration),
        ),
        None => Span::styled("- ".to_owned(), style(palette.markdown.list_item)),
    }
}

fn task_box(checked: bool, palette: &MarkdownPalette) -> Span<'static> {
    let glyph = if checked { "☑ " } else { "☐ " };
    Span::styled(glyph.to_owned(), style(palette.markdown.list_item))
}

fn layout_code(
    language: &str,
    text: &str,
    width: usize,
    palette: &MarkdownPalette,
    out: &mut Vec<Line<'static>>,
) {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if let Some(lines) = highlight::highlight_code(language, body, &palette.code) {
        out.extend(lines.iter().flat_map(|line| wrap_spans(&line.spans, width)));
        return;
    }
    let plain = style(palette.markdown.code_block);
    out.extend(body.split('\n').flat_map(|line| wrap_spans(&[Span::styled(line, plain)], width)));
}

/// Wraps inline pieces. `role` replaces the role of every piece and adds
/// `modifiers`; headings use it to take the heading colour.
fn wrap_pieces(
    pieces: &[Piece],
    width: usize,
    palette: &MarkdownPalette,
    role: Option<(Role, Modifier)>,
    context: Context,
) -> Vec<Line<'static>> {
    let spans: Vec<Span<'_>> = pieces
        .iter()
        .map(|piece| {
            let style = match role {
                Some((role, modifiers)) => piece_style(role, piece.modifiers | modifiers, palette),
                None => piece_style(piece.role, piece.modifiers, palette),
            };
            let style = if context.quoted { quote_style(piece, style, palette) } else { style };
            Span::styled(resolve_breaks(&piece.text, context.nested), style)
        })
        .collect();
    wrap_spans(&spans, width)
}

/// Replaces the soft-break marks of one piece: a line break inside a quote
/// or list item, a space anywhere else.
fn resolve_breaks(text: &str, nested: bool) -> Cow<'_, str> {
    if !text.contains('\u{0}') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace('\u{0}', if nested { "\n" } else { " " }))
}

pub(crate) fn piece_style(role: Role, modifiers: Modifier, palette: &MarkdownPalette) -> Style {
    let colors = &palette.markdown;
    let color = match role {
        Role::Text => colors.text,
        Role::Heading => colors.heading,
        Role::Emphasis => colors.emphasis,
        Role::Strong => colors.strong,
        Role::Code => colors.code,
        Role::LinkText => colors.link_text,
        Role::Link => colors.link,
        Role::Image => colors.image_text,
    };
    let underline = matches!(role, Role::LinkText | Role::Link);
    let extra = if underline { Modifier::UNDERLINED } else { Modifier::empty() };
    style(color).add_modifier(modifiers | extra)
}

/// Text under a quote is italic, and plain text also takes the quote's colour.
fn quote_style(piece: &Piece, own: Style, palette: &MarkdownPalette) -> Style {
    let colored = match piece.role {
        Role::Text => own.patch(style(palette.markdown.block_quote)),
        _ => own,
    };
    colored.add_modifier(Modifier::ITALIC)
}

pub(crate) fn style(color: Rgba) -> Style {
    Style::default().fg(color.to_color())
}

/// Puts `prefix` in front of the spans of `line`.
fn with_prefix(prefix: Vec<Span<'static>>, line: Line<'static>) -> Line<'static> {
    let mut spans = prefix;
    spans.extend(line.spans);
    Line::from(spans)
}
