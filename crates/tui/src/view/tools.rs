//! Tool calls as rows: inline rows for short calls, blocks for shell and edits.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::collapse::collapse_shell_output;
use super::layout::{framed, indent, wrap_text};
use super::model::{Part, Status, Tool, ToolKind};
use super::style::{SPACING, SYMBOLS, ViewStyle};
use crate::text::diff::{DiffLine, LineKind, parse_unified};
use crate::text::highlight::{filetype_for, highlight_code};
use crate::text::wrap::wrap_spans;
use crate::width::string_width;

/// The lines of a call whose output was opened: all of it.
pub(super) fn open_tool_lines(tool: &Tool, width: usize, style: &ViewStyle) -> Vec<Line<'static>> {
    match &tool.kind {
        ToolKind::Shell { command, workdir, output } => {
            shell_block(command, workdir.as_deref(), output, &tool.status, true, width, style)
        }
        _ => tool_lines(tool, width, style),
    }
}

/// Recolours a call that waits for a permission: a command whole, an edit in
/// its title.
pub(super) fn warn(tool: &Tool, lines: &mut [Line<'static>], style: &ViewStyle) {
    let warning = style.warning.to_color();
    let (from, title_only) = match tool.kind {
        ToolKind::Shell { .. } => (style.text.to_color(), false),
        _ => (style.muted.to_color(), true),
    };
    for line in lines {
        let title = line.spans.iter().any(|span| span.content.contains(SYMBOLS.edit.trim_end()));
        if title_only && !title {
            continue;
        }
        for span in &mut line.spans {
            if span.style.fg == Some(from) {
                span.style.fg = Some(warning);
            }
        }
    }
}

/// The lines of one tool call, without the blank line above it.
pub(super) fn tool_lines(tool: &Tool, width: usize, style: &ViewStyle) -> Vec<Line<'static>> {
    match &tool.kind {
        ToolKind::Shell { command, workdir, output } => {
            shell_block(command, workdir.as_deref(), output, &tool.status, false, width, style)
        }
        ToolKind::Edit { path, patch } => {
            edit_block(path, patch.as_deref(), &tool.status, width, style)
        }
        ToolKind::Read { path, offset, limit, loaded } => {
            read_rows(path, *offset, *limit, loaded, &tool.status, width, style)
        }
        ToolKind::Grep { pattern, path, matches } => {
            let label =
                search_label("Grep", pattern, path.as_deref(), *matches, "match", "matches");
            let row = Row { label: &label, given: !pattern.is_empty(), spinner: false };
            inline_row(SYMBOLS.searching, "Searching content…", row, &tool.status, width, style)
        }
        ToolKind::Glob { pattern, path, count } => {
            let label = search_label("Glob", pattern, path.as_deref(), *count, "match", "matches");
            let row = Row { label: &label, given: !pattern.is_empty(), spinner: false };
            inline_row(SYMBOLS.searching, "Finding files…", row, &tool.status, width, style)
        }
        ToolKind::Generic { name, input } => {
            let label = generic_label(name, input);
            let icon = if matches!(tool.status, Status::Failed(_)) {
                SYMBOLS.failed
            } else {
                SYMBOLS.done
            };
            let row = Row { label: &label, given: true, spinner: false };
            inline_row(icon, name, row, &tool.status, width, style)
        }
    }
}

/// Whether a part is a call that groups with its neighbours: a read, grep or glob.
fn is_exploration(part: &Part) -> bool {
    matches!(
        part,
        Part::Tool(Tool {
            kind: ToolKind::Read { .. } | ToolKind::Grep { .. } | ToolKind::Glob { .. },
            ..
        })
    )
}

/// The index just after the run of exploration calls that starts at `start`.
/// Equal to `start` when that part is not one.
pub(super) fn exploration_run_end(parts: &[Part], start: usize) -> usize {
    start + parts[start.min(parts.len())..].iter().take_while(|part| is_exploration(part)).count()
}

/// A run of exploration calls: a header that counts them, then each call's row.
pub(super) fn exploration_lines(
    calls: &[&Tool],
    followed: bool,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let running = !followed && calls.iter().any(|call| matches!(call.status, Status::Running));
    let verb = if running { "Exploring" } else { "Explored" };
    let muted = Style::new().fg(style.muted.to_color());
    let icon = if running { SYMBOLS.running } else { SYMBOLS.reading };
    let mut lines = vec![Line::from(vec![
        Span::raw(" ".repeat(SPACING.inset)),
        Span::styled(pad_icon(icon), muted),
        Span::styled(format!("{verb}: {}", exploration_summary(calls)), muted),
    ])];
    for call in calls {
        lines.extend(tool_lines(call, width, style));
    }
    lines
}

/// `1 read, 2 searches`: the calls counted by kind, in the order they first appear.
fn exploration_summary(calls: &[&Tool]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for call in calls {
        let name = match &call.kind {
            ToolKind::Read { .. } => "read",
            _ => "search",
        };
        match counts.iter_mut().find(|(kind, _)| *kind == name) {
            Some((_, count)) => *count += 1,
            None => counts.push((name, 1)),
        }
    }
    counts
        .iter()
        .map(|(name, count)| {
            let noun = match (*name, *count) {
                (_, 1) => (*name).to_owned(),
                ("search", _) => "searches".to_owned(),
                _ => format!("{name}s"),
            };
            format!("{count} {noun}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `Grep "pattern" in path (2 matches)`, the text the TypeScript session shows.
fn search_label(
    verb: &str,
    pattern: &str,
    path: Option<&str>,
    count: Option<u64>,
    one: &str,
    many: &str,
) -> String {
    let mut text = format!("{verb} \"{pattern}\"");
    if let Some(path) = path.filter(|path| !path.is_empty()) {
        text.push_str(&format!(" in {path}"));
    }
    if let Some(count) = count {
        let noun = if count == 1 { one } else { many };
        text.push_str(&format!(" ({count} {noun})"));
    }
    text
}

/// `name [key=value, ...]` with the primitive inputs of the call.
fn generic_label(name: &str, input: &[(String, String)]) -> String {
    if input.is_empty() {
        return name.to_owned();
    }
    let args: Vec<String> = input.iter().map(|(key, value)| format!("{key}={value}")).collect();
    format!("{name} [{}]", args.join(", ").replace(['\n', '\r'], " "))
}

/// What an inline row has to say.
struct Row<'a> {
    label: &'a str,
    /// Whether the call's main input has arrived.
    given: bool,
    /// Whether the icon gives way to the running mark.
    spinner: bool,
}

/// One inline row: the icon column and the label, or the pending text until the
/// call's input is known.
fn inline_row(
    icon: &str,
    pending: &str,
    row: Row<'_>,
    status: &Status,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let muted = Style::new().fg(style.muted.to_color());
    let Row { label, given, spinner } = row;
    if !given && !matches!(status, Status::Failed(_)) {
        let spans = vec![
            Span::raw(" ".repeat(SPACING.inset)),
            Span::styled(SYMBOLS.running, muted),
            Span::raw(" "),
            Span::styled(pending.to_owned(), muted),
        ];
        return vec![Line::from(spans)];
    }
    // A failed call keeps its icon and shows its label in the error colour.
    let label_style = if matches!(status, Status::Failed(_)) {
        Style::new().fg(style.error.to_color())
    } else {
        muted
    };
    let icon = if spinner { SYMBOLS.running } else { icon };
    let label_width = width.saturating_sub(SPACING.inset + SPACING.icon).max(1);
    let mut lines = wrap_text(label, label_width, label_style);
    for (index, line) in lines.iter_mut().enumerate() {
        let icon_cell = if index == 0 { pad_icon(icon) } else { " ".repeat(SPACING.icon) };
        line.spans.insert(0, Span::styled(icon_cell, label_style));
        line.spans.insert(0, Span::raw(" ".repeat(SPACING.inset)));
    }
    lines
}

/// The icon padded to the icon column.
fn pad_icon(glyph: &str) -> String {
    let used = string_width(glyph);
    format!("{glyph}{}", " ".repeat(SPACING.icon.saturating_sub(used)))
}

fn read_rows(
    path: &str,
    offset: Option<u64>,
    limit: Option<u64>,
    loaded: &[String],
    status: &Status,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let mut label = format!("Read {path}");
    if offset.is_some() || limit.is_some() {
        let start = offset.unwrap_or(1).max(1);
        let end =
            limit.map(|limit| (start + limit).saturating_sub(1).to_string()).unwrap_or_default();
        label.push_str(&format!(":{start}-{end}"));
    }
    let spinner = matches!(status, Status::Running);
    let row = Row { label: &label, given: !path.is_empty(), spinner };
    let mut lines = inline_row(SYMBOLS.reading, "Reading file…", row, status, width, style);
    if matches!(status, Status::Completed) {
        let muted = Style::new().fg(style.muted.to_color());
        for file in loaded {
            let line = Line::from(vec![
                Span::raw(" ".repeat(SPACING.inset)),
                Span::styled(format!("{}Loaded {file}", SYMBOLS.loaded), muted),
            ]);
            lines.push(line);
        }
    }
    lines
}

fn shell_block(
    command: &str,
    workdir: Option<&str>,
    output: &str,
    status: &Status,
    open: bool,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let background = Style::new().bg(style.raised.to_color());
    let inner = block_inner(width);
    let muted = Style::new().fg(style.muted.to_color());
    let text = Style::new().fg(style.text.to_color());
    let running = matches!(status, Status::Running);
    let mut items: Vec<Vec<Line<'static>>> = Vec::new();
    if command.is_empty() {
        items.push(wrap_text("Writing command…", inner, muted));
    } else {
        let mut shown_prefix = String::new();
        if let Some(dir) = workdir.filter(|dir| !dir.is_empty() && *dir != ".") {
            shown_prefix = format!("cd {dir} && ");
        }
        let prompt = if running { "" } else { SYMBOLS.shell_prompt };
        let input = format!("{prompt}{shown_prefix}{command}");
        let limit = if open { usize::MAX } else { SPACING.shell_lines };
        // A running command has its mark beside it, which takes two columns.
        let mark = if running { 2 } else { 0 };
        let max_chars = limit.saturating_mul(width.saturating_sub(8 + mark).max(20));
        let (collapsed_input, collapsed_output) =
            collapse_shell_output(&input, output.trim(), limit, max_chars);
        let mut command_lines =
            wrap_text(&collapsed_input, inner.saturating_sub(mark).max(1), text);
        command_lines.truncate(SPACING.shell_command_lines);
        if running {
            for (index, line) in command_lines.iter_mut().enumerate() {
                let lead = if index == 0 { pad_icon(SYMBOLS.running) } else { "  ".to_owned() };
                line.spans.insert(0, Span::styled(lead, text));
            }
        }
        items.push(command_lines);
        if !collapsed_output.is_empty() {
            items.push(wrap_text(&collapsed_output, inner, muted));
        }
    }
    if let Status::Failed(error) = status {
        items.push(wrap_text(error, inner, Style::new().fg(style.error.to_color())));
    }
    block(items, width, style, background)
}

fn edit_block(
    path: &str,
    patch: Option<&str>,
    status: &Status,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let background = Style::new().bg(style.raised.to_color());
    let muted = Style::new().fg(style.muted.to_color());
    let inner = block_inner(width);
    let title = if path.is_empty() {
        vec![Line::from(Span::styled("Preparing edit…", muted))]
    } else {
        let label = format!("{}Edit {path}", SYMBOLS.edit);
        wrap_text(&label, inner, muted)
    };
    let mut items = vec![title];
    if let Some(patch) = patch {
        let diff_width = inner.saturating_sub(2 * SPACING.diff_indent).max(1);
        let mut diff = diff_lines(path, patch, diff_width, style);
        indent(&mut diff, SPACING.diff_indent);
        items.push(diff);
    }
    if let Status::Failed(error) = status {
        items.push(wrap_text(error, inner, Style::new().fg(style.error.to_color())));
    }
    block(items, width, style, background)
}

/// The width the content of a block tool may use.
fn block_inner(width: usize) -> usize {
    width.saturating_sub(1 + 2 * SPACING.block_pad).max(1)
}

/// A raised block with a bar on the left: items are separated by a blank line, with a blank row above and below.
fn block(
    items: Vec<Vec<Line<'static>>>,
    width: usize,
    style: &ViewStyle,
    background: Style,
) -> Vec<Line<'static>> {
    let bar = background.fg(style.block_border.to_color());
    let mut lines = vec![framed(None, bar, background, width)];
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            lines.push(framed(None, bar, background, width));
        }
        for line in item {
            lines.push(framed(Some(line), bar, background, width));
        }
    }
    lines.push(framed(None, bar, background, width));
    lines
}

/// The rows of a patch as the session shows it: a line number, the sign and the
/// highlighted code, with wrapped code hanging under the code column. Context
/// lines show their new-file number, as the TypeScript session does. Hunk
/// headers are left out.
fn diff_lines(path: &str, patch: &str, width: usize, style: &ViewStyle) -> Vec<Line<'static>> {
    diff_preview(path, patch, width, style)
}

pub(crate) fn diff_preview(
    path: &str,
    patch: &str,
    width: usize,
    style: &ViewStyle,
) -> Vec<Line<'static>> {
    let mut lines = parse_unified(patch);
    // The first hunk starts the block, so only the later ones are named.
    if lines.first().is_some_and(|line| line.kind == LineKind::Hunk) {
        lines.remove(0);
    }
    let digits = lines
        .iter()
        .filter_map(|line| line.old_number.max(line.new_number))
        .max()
        .map_or(1, |largest| largest.to_string().len());
    let gutter = digits + 4;
    let code_width = width.saturating_sub(gutter).max(1);
    let mut rows = Vec::new();
    let code_lines: Vec<DiffLine<'_>> =
        lines.iter().copied().filter(|line| line.kind != LineKind::Hunk).collect();
    let mut highlighted = diff_code(path, &code_lines, style).into_iter();
    for line in &lines {
        let colors = &style.diff;
        if line.kind == LineKind::Hunk {
            let header = Style::new().fg(colors.text_hunk_header.to_color());
            rows.extend(wrap_text(&format!(" {}", line.text), width, header));
            continue;
        }
        let Some(code) = highlighted.next() else { break };
        let (number, sign, sign_color, margin, content) = match line.kind {
            LineKind::Added => (
                line.new_number,
                "+",
                colors.highlight_added,
                colors.line_number_added,
                colors.added,
            ),
            LineKind::Removed => (
                line.old_number,
                "-",
                colors.highlight_removed,
                colors.line_number_removed,
                colors.removed,
            ),
            _ => (line.new_number, " ", colors.text_context, colors.context, colors.context),
        };
        let number = number.map_or_else(String::new, |value| value.to_string());
        let margin = Style::new().bg(margin.to_color());
        let number_style = margin.fg(colors.line_number_text.to_color());
        let content = Style::new().bg(content.to_color());
        for (index, row) in wrap_spans(&code.spans, code_width).into_iter().enumerate() {
            let mut spans = if index == 0 {
                vec![
                    Span::styled(format!(" {number:>digits$}"), number_style),
                    Span::styled(format!(" {sign}"), margin.fg(sign_color.to_color())),
                    Span::styled(" ", margin),
                ]
            } else {
                vec![Span::styled(" ".repeat(gutter), margin)]
            };
            let used: usize = row.spans.iter().map(|span| string_width(&span.content)).sum();
            spans.extend(
                row.spans
                    .into_iter()
                    .map(|span| Span::styled(span.content, span.style.patch(content))),
            );
            spans.push(Span::styled(" ".repeat(code_width.saturating_sub(used)), content));
            rows.push(Line::from(spans));
        }
    }
    rows
}

/// The code of the patch's lines, highlighted as one text for the language
/// of the file's name.
fn diff_code(path: &str, lines: &[DiffLine<'_>], style: &ViewStyle) -> Vec<Line<'static>> {
    let text: Vec<&str> = lines.iter().map(|line| line.text).collect();
    let code = &style.markdown.code;
    highlight_code(&filetype_for(path), &text.join("\n"), code).unwrap_or_else(|| {
        let plain = Style::new().fg(style.text.to_color());
        text.iter().map(|line| Line::from(Span::styled((*line).to_owned(), plain))).collect()
    })
}
