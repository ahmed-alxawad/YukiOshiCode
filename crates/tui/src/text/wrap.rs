//! Word wrapping of styled text to a number of terminal cells.
//!
//! This follows how OpenTUI draws a `<text>` with `wrapMode="word"`. A line
//! breaks after a space, a tab, punctuation, a slash, a bracket or an
//! ideograph when the text before it fits. Spaces at the end of a line do not count. A word
//! that cannot fit on any line is cut at the last grapheme that fits. Tabs
//! are two cells wide.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use crate::width::grapheme_width;

const TAB_CELLS: &str = "  ";

/// One grapheme of the input with the style it was written with.
struct Cell<'a> {
    text: &'a str,
    style: Style,
    width: usize,
}

/// Wraps a list of styled spans to `width` cells. Newlines start new lines.
/// Every output line keeps the styles of the input it came from.
pub fn wrap_spans(spans: &[Span<'_>], width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let cells = collect_cells(spans);
    let mut lines = Vec::new();
    for range in hard_lines(&cells) {
        let mut start = range.start;
        while start < range.end {
            let end = break_point(&cells[start..range.end], width) + start;
            lines.push(build_line(&cells[start..end]));
            start = end;
        }
        if range.is_empty() {
            lines.push(Line::default());
        }
    }
    lines
}

fn collect_cells<'a>(spans: &'a [Span<'a>]) -> Vec<Cell<'a>> {
    let mut cells = Vec::new();
    for span in spans {
        let style = span.style;
        for grapheme in span.content.graphemes(true) {
            if grapheme == "\t" {
                cells.extend(TAB_CELLS.graphemes(true).map(|space| Cell {
                    text: space,
                    style,
                    width: 1,
                }));
            } else {
                cells.push(Cell { text: grapheme, style, width: grapheme_width(grapheme) });
            }
        }
    }
    cells
}

/// Splits the cells at newlines. A newline cell is not kept in any range.
fn hard_lines(cells: &[Cell<'_>]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (index, cell) in cells.iter().enumerate() {
        if cell.text == "\n" || cell.text == "\r\n" {
            ranges.push(start..index);
            start = index + 1;
        }
    }
    ranges.push(start..cells.len());
    ranges
}

/// Ideographs, kana and hangul may break after any character, like spaces do.
fn is_break_after(text: &str) -> bool {
    // The set was read off the real OpenTUI, one character at a time.
    if matches!(
        text,
        " " | "-"
            | "/"
            | "\\"
            | "."
            | ","
            | ";"
            | ":"
            | "!"
            | "?"
            | "("
            | ")"
            | "["
            | "]"
            | "{"
            | "}"
    ) {
        return true;
    }
    text.chars().next().is_some_and(is_wide_script)
}

/// Closing punctuation such as the `,` in `),` stays with the mark before it.
fn joins_punctuation(current: &str, next: &str) -> bool {
    current.starts_with(|c: char| c.is_ascii_punctuation()) && matches!(next, "," | ";")
}

fn is_wide_script(character: char) -> bool {
    matches!(character as u32,
        0x3000..=0x303F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

fn is_space(text: &str) -> bool {
    text == " "
}

/// The number of cells, from the start of `cells`, that form the next line.
/// Returns at least one cell so that wrapping always makes progress.
fn break_point(cells: &[Cell<'_>], width: usize) -> usize {
    let mut best = None;
    let mut trimmed = 0;
    let mut total = 0;
    let mut has_text = false;
    let mut fit_end = 0;
    let mut overflow = false;
    for (index, cell) in cells.iter().enumerate() {
        total += cell.width;
        if total <= width {
            fit_end = index + 1;
        }
        if !is_space(cell.text) {
            has_text = true;
            trimmed = total;
        }
        // Without any text yet the run of spaces counts in full.
        let measured = if has_text { trimmed } else { total };
        if measured > width {
            overflow = true;
            break;
        }
        let next = cells.get(index + 1).map_or("", |cell| cell.text);
        if is_break_after(cell.text) && !joins_punctuation(cell.text, next) {
            best = Some(index + 1);
        }
    }
    if !overflow {
        return cells.len();
    }
    if let Some(end) = best {
        return end;
    }
    fit_end.max(1)
}

/// Joins cells that share a style into spans.
fn build_line(cells: &[Cell<'_>]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for cell in cells {
        match spans.last_mut() {
            Some(last) if last.style == cell.style => last.content.to_mut().push_str(cell.text),
            _ => spans.push(Span::styled(cell.text.to_owned(), cell.style)),
        }
    }
    Line::from(spans)
}
