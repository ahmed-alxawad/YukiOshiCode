//! Unified patches: splitting them into hunks and chunks, and drawing them
//! as lines with a line-number gutter, a `+`/`-` sign and the diff colours.
//!
//! The splitting rules follow `util/diff.ts`. Drawing is the unified view of
//! OpenTUI's `<diff>` with line numbers shown.

use std::borrow::Cow;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::text::markdown::style;
use crate::theme::DiffColors;
use crate::width::string_width;

const ADDED_HEADER_PREFIX: &str = "@@ -0,0 +1,";

/// One hunk of a patch. `patch` is a complete patch: the file header plus the hunk.
#[derive(Debug, Clone, PartialEq)]
pub struct PatchHunk<'a> {
    pub patch: Cow<'a, str>,
    pub header: Option<&'a str>,
    pub rows: usize,
}

/// A slice of a new-file patch, with its own `@@ -0,0 +start,count @@` header.
#[derive(Debug, Clone, PartialEq)]
pub struct AddedPatchChunk<'a> {
    pub patch: String,
    pub lines: Vec<&'a str>,
    pub rows: usize,
}

/// Splits a new-file patch into chunks of `size` lines. Returns `None` for
/// anything else: patches with context or removed lines would need old and
/// new line numbers recomputed at every cut, so they are not split.
pub fn split_added_patch(patch: &str, size: usize) -> Option<Vec<AddedPatchChunk<'_>>> {
    let (header_start, header_end, count) = find_added_header(patch)?;
    let mut lines: Vec<&str> = patch[header_end..]
        .strip_suffix('\n')
        .unwrap_or(&patch[header_end..])
        .split('\n')
        .collect();
    let marker = match lines.last() {
        Some(last) if last.starts_with("\\ No newline at end of file") => lines.pop(),
        _ => None,
    };
    if lines.len() != count || lines.iter().any(|line| !line.starts_with('+')) {
        return None;
    }
    let prefix = &patch[..header_start];
    let size = size.max(1);
    let chunks = lines
        .chunks(size)
        .enumerate()
        .map(|(index, slice)| {
            let start = index * size;
            let last = start + size >= count;
            let mut text =
                format!("{prefix}@@ -0,0 +{},{} @@\n{}", start + 1, slice.len(), slice.join("\n"));
            if let (Some(marker), true) = (marker, last) {
                text.push('\n');
                text.push_str(marker);
            }
            AddedPatchChunk { patch: text, lines: slice.to_vec(), rows: slice.len() }
        })
        .collect();
    Some(chunks)
}

/// Finds the `@@ -0,0 +1,N @@` header line. Returns its start, the start of
/// the line after it and N.
fn find_added_header(patch: &str) -> Option<(usize, usize, usize)> {
    let mut offset = 0;
    for line in patch.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix(ADDED_HEADER_PREFIX) {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() && rest[digits.len()..].starts_with(" @@") && line.ends_with('\n')
            {
                return Some((offset, offset + line.len(), digits.parse().ok()?));
            }
        }
        offset += line.len();
    }
    None
}

/// Splits a patch at its hunk headers. A patch with at most one hunk is one hunk.
pub fn split_patch_hunks(patch: &str) -> Vec<PatchHunk<'_>> {
    let starts = hunk_starts(patch);
    if starts.len() <= 1 {
        return vec![PatchHunk { patch: Cow::Borrowed(patch), header: None, rows: 0 }];
    }
    let prefix = &patch[..starts[0]];
    starts
        .iter()
        .enumerate()
        .map(|(index, &start)| {
            let end = starts.get(index + 1).copied().unwrap_or(patch.len());
            let line_end = patch[start..].find('\n').map_or(end, |newline| start + newline);
            let body = &patch[start..end];
            let text = if prefix.is_empty() {
                Cow::Borrowed(body)
            } else {
                Cow::Owned(format!("{prefix}{body}"))
            };
            PatchHunk { patch: text, header: Some(&patch[start..line_end]), rows: hunk_rows(body) }
        })
        .collect()
}

/// Byte offsets of the lines that start with a hunk header.
fn hunk_starts(patch: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut offset = 0;
    for line in patch.split_inclusive('\n') {
        if is_hunk_header(line.trim_end_matches(['\n', '\r'])) {
            starts.push(offset);
        }
        offset += line.len();
    }
    starts
}

/// `@@ -a[,b] +c[,d] @@` with any text after it.
fn is_hunk_header(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("@@ -") else { return false };
    let Some(rest) = skip_range(rest) else { return false };
    let Some(rest) = rest.strip_prefix(" +") else { return false };
    skip_range(rest).is_some_and(|tail| tail.starts_with(" @@"))
}

/// Skips `digits[,digits]` and returns what follows.
fn skip_range(text: &str) -> Option<&str> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let rest = &text[digits..];
    match rest.strip_prefix(',') {
        Some(after) => {
            let count = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            (count > 0).then(|| &after[count..])
        }
        None => Some(rest),
    }
}

/// Rows a hunk takes on screen: each run of removed and added lines shares
/// rows, the longer side deciding how many. Lines of another kind take one row.
fn hunk_rows(hunk: &str) -> usize {
    let body = hunk.strip_suffix('\n').unwrap_or(hunk);
    let lines: Vec<&str> = body.split('\n').skip(1).collect();
    let mut rows = 0;
    let mut index = 0;
    while index < lines.len() {
        match lines[index].chars().next() {
            Some('\\') => index += 1,
            Some('+' | '-') => {
                let (mut added, mut removed) = (0, 0);
                while let Some(change) = lines.get(index).and_then(|line| line.chars().next()) {
                    match change {
                        '+' => added += 1,
                        '-' => removed += 1,
                        _ => break,
                    }
                    index += 1;
                }
                rows += added.max(removed);
            }
            _ => {
                rows += 1;
                index += 1;
            }
        }
    }
    rows
}

/// One line of a unified diff, with the line numbers it has in each file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Added,
    Removed,
    Context,
    Hunk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLine<'a> {
    pub kind: LineKind,
    pub old_number: Option<usize>,
    pub new_number: Option<usize>,
    pub text: &'a str,
}

/// Reads the body of a unified patch. Lines before the first hunk (file
/// headers) and "no newline" markers are skipped.
pub fn parse_unified(patch: &str) -> Vec<DiffLine<'_>> {
    let mut lines = Vec::new();
    let (mut old, mut new) = (0usize, 0usize);
    for line in patch.lines() {
        if let Some((old_start, new_start)) = hunk_start_numbers(line) {
            old = old_start;
            new = new_start;
            lines.push(DiffLine {
                kind: LineKind::Hunk,
                old_number: None,
                new_number: None,
                text: line,
            });
            continue;
        }
        let Some(first) = line.chars().next() else {
            continue;
        };
        if lines.is_empty() || first == '\\' {
            continue;
        }
        let text = &line[1..];
        let line_kind = match first {
            '+' => LineKind::Added,
            '-' => LineKind::Removed,
            ' ' => LineKind::Context,
            _ => continue,
        };
        let entry = match line_kind {
            LineKind::Added => {
                new += 1;
                DiffLine { kind: line_kind, old_number: None, new_number: Some(new - 1), text }
            }
            LineKind::Removed => {
                old += 1;
                DiffLine { kind: line_kind, old_number: Some(old - 1), new_number: None, text }
            }
            _ => {
                old += 1;
                new += 1;
                DiffLine {
                    kind: line_kind,
                    old_number: Some(old - 1),
                    new_number: Some(new - 1),
                    text,
                }
            }
        };
        lines.push(entry);
    }
    lines
}

/// The old and new start lines of a `@@ -a,b +c,d @@` header.
fn hunk_start_numbers(line: &str) -> Option<(usize, usize)> {
    if !is_hunk_header(line) {
        return None;
    }
    let mut parts = line.split_whitespace().skip(1);
    let old = parts.next()?.trim_start_matches('-').split(',').next()?.parse().ok()?;
    let new = parts.next()?.trim_start_matches('+').split(',').next()?.parse().ok()?;
    Some((old, new))
}

/// The colours a diff view uses.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DiffPalette {
    pub colors: DiffColors,
}

/// Draws a unified patch as lines `width` cells wide. Line numbers share one
/// gutter width, so the code of every line lines up.
pub fn render_unified(patch: &str, width: usize, palette: &DiffPalette) -> Vec<Line<'static>> {
    let lines = parse_unified(patch);
    let digits = lines
        .iter()
        .filter_map(|line| line.old_number.max(line.new_number))
        .max()
        .map_or(1, |largest| largest.to_string().len());
    lines.iter().map(|line| render_line(line, digits, width, palette)).collect()
}

fn render_line(
    line: &DiffLine<'_>,
    digits: usize,
    width: usize,
    palette: &DiffPalette,
) -> Line<'static> {
    let colors = &palette.colors;
    if line.kind == LineKind::Hunk {
        return Line::styled(format!(" {}", line.text), style(colors.text_hunk_header));
    }
    let (background, text_color, number_color, sign_color, sign) = match line.kind {
        LineKind::Added => {
            (colors.added, colors.text_added, colors.line_number_added, colors.highlight_added, "+")
        }
        LineKind::Removed => (
            colors.removed,
            colors.text_removed,
            colors.line_number_removed,
            colors.highlight_removed,
            "-",
        ),
        _ => {
            (colors.context, colors.text_context, colors.line_number_text, colors.text_context, " ")
        }
    };
    let number = line.new_number.or(line.old_number).unwrap_or(0);
    let number_text = if number == 0 { " ".repeat(digits) } else { format!("{number:>digits$}") };
    let gutter = Style::default().fg(number_color.to_color()).bg(background.to_color());
    let sign_style = Style::default().fg(sign_color.to_color()).bg(background.to_color());
    let body = Style::default().fg(text_color.to_color()).bg(background.to_color());
    let mut spans = vec![
        Span::styled(format!(" {number_text} "), gutter),
        Span::styled(sign.to_owned(), sign_style),
        Span::styled(line.text.to_owned(), body),
    ];
    let used = string_width(&spans.iter().map(|span| span.content.as_ref()).collect::<String>());
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), body));
    }
    Line::from(spans)
}
