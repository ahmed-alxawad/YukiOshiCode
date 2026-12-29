//! Layout of the transcript. Every row of a message is turned into lines
//! of a given width, with the same spacing the TypeScript session uses.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use super::model::{Assistant, Footer, Message, Part};
use super::style::{SPACING, SYMBOLS, ViewStyle};
use super::tools;
use crate::color::Rgba;
use crate::text::markdown;
use crate::text::wrap::wrap_spans;

/// An empty line. Rows start with one, so that they do not touch.
pub(super) fn blank_line() -> Line<'static> {
    Line::default()
}

/// The text of a part that is shown: reasoning without the placeholder the providers leave.
pub(super) fn reasoning_text(text: &str) -> String {
    text.replace("[REDACTED]", "").trim().to_owned()
}

/// Puts `cells` spaces in front of every line.
pub(super) fn indent(lines: &mut [Line<'static>], cells: usize) {
    if cells == 0 {
        return;
    }
    for line in lines.iter_mut() {
        line.spans.insert(0, Span::raw(" ".repeat(cells)));
    }
}

/// Wraps plain text to `width` cells in one style.
pub(super) fn wrap_text(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    wrap_spans(&[Span::styled(text.to_owned(), style)], width.max(1))
}

/// Pads a line with spaces to `width` cells, so that its background covers the row.
pub(super) fn fill_to(mut line: Line<'static>, width: usize, background: Style) -> Line<'static> {
    let used = line.width();
    if used < width {
        line.spans.push(Span::styled(" ".repeat(width - used), background));
    }
    line
}

/// Lays out a message as the rows it is shown in. Each row is a list of lines,
/// led by a blank line; a row with nothing to show is an empty list.
pub(super) fn message_rows(
    message: &Message,
    width: usize,
    style: &ViewStyle,
) -> Vec<Vec<Line<'static>>> {
    match message {
        Message::User { text } => {
            let color = style.agent_color(0);
            vec![with_leading_blank(user_lines(text, width, style, color))]
        }
        Message::Assistant(assistant) => assistant_rows(assistant, width, style),
    }
}

fn assistant_rows(
    assistant: &Assistant,
    width: usize,
    style: &ViewStyle,
) -> Vec<Vec<Line<'static>>> {
    let mut rows: Vec<Vec<Line<'static>>> = assistant
        .parts
        .iter()
        .map(|part| with_leading_blank(part_lines(part, width, style)))
        .collect();
    rows.push(with_leading_blank(footer_lines(assistant, width, style)));
    rows
}

/// The lines of one assistant part. Parts with nothing to show have no lines.
pub(super) fn part_lines(part: &Part, width: usize, style: &ViewStyle) -> Vec<Line<'static>> {
    match part {
        Part::Text(text) => text_body(text, width, style),
        Part::Reasoning(text) => reasoning_body(&reasoning_text(text), width, style),
        Part::Tool(tool) => tools::tool_lines(tool, width, style),
    }
}

/// Assistant text as markdown, indented under the turn.
pub(super) fn text_body(text: &str, width: usize, style: &ViewStyle) -> Vec<Line<'static>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let inner = text_width(width);
    let mut lines = markdown::render(trimmed, inner, &style.markdown);
    indent(&mut lines, SPACING.inset);
    lines
}

/// The width the markdown of assistant text may use.
pub(super) fn text_width(width: usize) -> usize {
    width.saturating_sub(SPACING.inset).max(1)
}

/// Reasoning: a header, then the body behind a bar.
fn reasoning_body(text: &str, width: usize, style: &ViewStyle) -> Vec<Line<'static>> {
    if text.is_empty() {
        return Vec::new();
    }
    let bar = Style::new().fg(style.reasoning_border.to_color());
    let header_style = Style::new().fg(style.warning.to_color());
    let mut lines = vec![indented_span(SPACING.inset, "Thought", header_style)];
    let inner = width.saturating_sub(SPACING.inset + 1 + SPACING.reasoning_pad).max(1);
    let body = markdown::render(text, inner, &style.markdown);
    lines.push(blank_line());
    for mut line in body {
        line.spans.insert(0, Span::raw(" ".repeat(SPACING.reasoning_pad)));
        line.spans.insert(0, Span::styled(SYMBOLS.bar, bar));
        line.spans.insert(0, Span::raw(" ".repeat(SPACING.inset)));
        lines.push(line);
    }
    lines
}

/// One line of text at `cells` in from the left edge.
pub(super) fn indented_span(cells: usize, text: &str, style: Style) -> Line<'static> {
    Line::from(vec![Span::raw(" ".repeat(cells)), Span::styled(text.to_owned(), style)])
}

/// The user's message in a bar of the agent's colour, on the raised background.
pub(super) fn user_lines(
    text: &str,
    width: usize,
    style: &ViewStyle,
    bar: Rgba,
) -> Vec<Line<'static>> {
    let background = Style::new().bg(style.raised.to_color());
    let bar_style = background.fg(bar.to_color());
    let inner = width.saturating_sub(1 + 2 * SPACING.user_pad).max(1);
    let body_style = background.fg(style.text.to_color());
    let wrapped = wrap_text(text.trim(), inner, body_style);
    let mut lines = Vec::with_capacity(wrapped.len() + 2);
    lines.push(framed(None, bar_style, background, width));
    for line in wrapped {
        lines.push(framed(Some(line), bar_style, background, width));
    }
    lines.push(framed(None, bar_style, background, width));
    lines
}

/// A row of a raised block: the bar, the padding, the content, filled to the width.
pub(super) fn framed(
    content: Option<Line<'static>>,
    bar: Style,
    background: Style,
    width: usize,
) -> Line<'static> {
    let mut spans = vec![
        Span::styled(SYMBOLS.bar, bar),
        Span::styled(" ".repeat(SPACING.user_pad), background),
    ];
    if let Some(line) = content {
        spans.extend(line.spans);
    }
    let line = Line::from(spans).style(background);
    fill_to(line, width, background)
}

/// The footer under an assistant turn: an error first when there is one, then the agent, model and duration.
pub(super) fn footer_lines(
    assistant: &Assistant,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let footer = &assistant.footer;
    let mut lines = Vec::new();
    if let Some(error) = footer.error.as_deref().filter(|_| !footer.interrupted) {
        let text = format!("Error: {error}");
        let mut error_lines =
            wrap_text(&text, text_width(width), Style::new().fg(style.error.to_color()));
        indent(&mut error_lines, SPACING.inset);
        lines.extend(error_lines);
        lines.push(blank_line());
    }
    lines.push(footer_line(assistant, footer, style));
    lines
}

fn footer_line(assistant: &Assistant, footer: &Footer, style: &ViewStyle) -> Line<'static> {
    let muted = Style::new().fg(style.muted.to_color());
    let agent_style = if footer.error.is_some() || footer.interrupted {
        muted
    } else {
        Style::new().fg(style.agent_color(assistant.agent_slot).to_color())
    };
    let mut spans = vec![
        Span::raw(" ".repeat(SPACING.inset)),
        Span::styled(titlecase(&assistant.agent), agent_style),
        Span::styled(format!("{}{}", SYMBOLS.separator, assistant.model), muted),
    ];
    if let Some(ms) = footer.duration_ms {
        spans.push(Span::styled(format!("{}{}", SYMBOLS.separator, format_duration(ms)), muted));
    }
    if footer.interrupted {
        spans.push(Span::styled(format!("{}interrupted", SYMBOLS.separator), muted));
    }
    Line::from(spans)
}

/// Capitalises the first letter of every word, as the TypeScript `titlecase` does.
pub(super) fn titlecase(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_word_start = true;
    for grapheme in text.graphemes(true) {
        let is_word = grapheme.chars().all(|c| c.is_alphanumeric() || c == '_');
        if at_word_start && is_word {
            out.push_str(&grapheme.to_uppercase());
        } else {
            out.push_str(grapheme);
        }
        at_word_start = !is_word;
    }
    out
}

/// Compact elapsed time, the same text as `@yukioshi/util/duration`.
pub(super) fn format_duration(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    if ms < 60_000 {
        return format!("{:.1}s", ms as f64 / 1_000.0);
    }
    if ms < 3_600_000 {
        return format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1_000);
    }
    if ms < 86_400_000 {
        return format!("{}h {}m", ms / 3_600_000, (ms % 3_600_000) / 60_000);
    }
    format!("{}d {}h", ms / 86_400_000, (ms % 86_400_000) / 3_600_000)
}

/// A row starts with a blank line, as the TypeScript rows have a top margin of one line.
/// Rows with nothing to show have no lines at all.
pub(super) fn with_leading_blank(mut body: Vec<Line<'static>>) -> Vec<Line<'static>> {
    if body.is_empty() {
        return body;
    }
    body.insert(0, blank_line());
    body
}
