//! Finds where oldString sits in the file. The tiers are tried in turn: exact text, text with folded
//! typography, and lines compared with their trailing white space ignored. The text is matched in the view the
//! Read tool shows, which has `\n` for every line ending, and the spans are mapped back to the file.

use super::endings;
use super::text::{fold, same_line};

const CRLF: &str = "\r\n";

/// A byte range of the file text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

/// What each match is replaced with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replacement {
    /// The same text for every match.
    Fixed(String),
    /// Line breaks take the endings of the match they replace; `fallback` applies to lines beyond those.
    Regional { text: String, fallback: &'static str },
}

/// The matches of oldString in a file, and what replaces them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub spans: Vec<Span>,
    pub replacement: Replacement,
}

impl Found {
    /// The file text with the first match replaced, or every match when `every` is set.
    pub fn render(&self, source: &str, every: bool) -> String {
        let take = if every { self.spans.len() } else { self.spans.len().min(1) };
        let mut out = String::with_capacity(source.len());
        let mut cursor = 0;
        for span in &self.spans[..take] {
            out.push_str(&source[cursor..span.start]);
            match &self.replacement {
                Replacement::Fixed(text) => out.push_str(text),
                Replacement::Regional { text, fallback } => {
                    let region = &source[span.start..span.end];
                    let ending = endings::line_ending(region, fallback);
                    out.push_str(&endings::with_region_endings(region, text, ending));
                }
            }
            cursor = span.end;
        }
        out.push_str(&source[cursor..]);
        out
    }
}

/// The matches for an edit whose strings differ only in `\r`: the bytes are matched as they are.
pub fn exact_bytes(source: &str, old: &str, new: &str) -> Found {
    let spans = exact_spans(source, old);
    Found { spans, replacement: Replacement::Fixed(new.to_owned()) }
}

/// The matches for every other edit: matched in the LF view, with the line endings of the file kept.
pub fn find(source: &str, old: &str, new: &str) -> Found {
    let search = old.replace(CRLF, "\n");
    let new_view = new.replace(CRLF, "\n");
    if !source.contains('\r') {
        let spans = locate(source, &search);
        return Found { spans, replacement: Replacement::Fixed(new_view) };
    }
    let view = source.replace(CRLF, "\n");
    let removed = removed_positions(source);
    let spans = locate(&view, &search)
        .into_iter()
        .map(|span| Span {
            start: to_source(&removed, span.start),
            end: to_source(&removed, span.end),
        })
        .collect();
    let fallback = endings::line_ending(source, "\n");
    Found { spans, replacement: Replacement::Regional { text: new_view, fallback } }
}

/// For each `\r\n` of the file, the view offset of its `\n`. Entries are in order and strictly increasing.
fn removed_positions(source: &str) -> Vec<usize> {
    source
        .match_indices(CRLF)
        .enumerate()
        .map(|(ordinal, (position, _))| position - ordinal)
        .collect()
}

/// Maps an offset in the LF view to the file: each `\r` removed before it adds one byte.
fn to_source(removed: &[usize], offset: usize) -> usize {
    offset + removed.partition_point(|&position| position < offset)
}

fn exact_spans(text: &str, search: &str) -> Vec<Span> {
    text.match_indices(search)
        .map(|(start, found)| Span { start, end: start + found.len() })
        .collect()
}

/// The spans of `search` in `view`, from the first tier that finds any.
fn locate(view: &str, search: &str) -> Vec<Span> {
    let exact = exact_spans(view, search);
    if !exact.is_empty() {
        return exact;
    }
    let folded_spans = find_folded(view, search);
    if !folded_spans.is_empty() {
        return folded_spans;
    }
    find_lines(view, search)
}

/// Whether the folded `needle` occurs in `haystack`.
pub fn folded_contains(haystack: &str, needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().map(fold).collect();
    if needle.is_empty() {
        return true;
    }
    let mut start = 0;
    while let Some(value) = haystack[start..].chars().next() {
        if folded_prefix(&haystack[start..], &needle).is_some() {
            return true;
        }
        start += value.len_utf8();
    }
    false
}

/// Every non-overlapping occurrence of `search` with folded typography, found left to right.
fn find_folded(view: &str, search: &str) -> Vec<Span> {
    let needle: Vec<char> = search.chars().map(fold).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut start = 0;
    while let Some(value) = view[start..].chars().next() {
        match folded_prefix(&view[start..], &needle) {
            Some(length) => {
                spans.push(Span { start, end: start + length });
                start += length;
            }
            None => start += value.len_utf8(),
        }
    }
    spans
}

/// The byte length of the prefix of `text` that folds to `needle`, if there is one.
fn folded_prefix(text: &str, needle: &[char]) -> Option<usize> {
    let mut consumed = 0;
    let mut chars = text.chars();
    for expected in needle {
        let value = chars.next()?;
        if fold(value) != *expected {
            return None;
        }
        consumed += value.len_utf8();
    }
    Some(consumed)
}

/// One line of the view: where it starts and ends, its text without the `\n`, where its content ends before a
/// `\r`, and whether it had a `\n`.
struct Line<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    content_end: usize,
    newline: bool,
}

fn line_spans(view: &str) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for segment in view.split_inclusive('\n') {
        let newline = segment.ends_with('\n');
        let text = if newline { &segment[..segment.len() - 1] } else { segment };
        let content_end = start + text.len() - usize::from(text.ends_with('\r'));
        lines.push(Line { start, end: start + segment.len(), text, content_end, newline });
        start += segment.len();
    }
    lines
}

/// Runs of whole lines whose text equals the lines of `search` when trailing white space is ignored. A match
/// that would overlap an earlier one is skipped.
fn find_lines(view: &str, search: &str) -> Vec<Span> {
    let trailing_newline = search.ends_with('\n');
    let mut expected: Vec<&str> = search.split('\n').collect();
    if trailing_newline {
        expected.pop();
    }
    let lines = line_spans(view);
    let mut found: Vec<Span> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(actual) = lines.get(index..index + expected.len()) else {
            continue;
        };
        if !actual.iter().zip(&expected).all(|(item, want)| same_line(item.text, want)) {
            continue;
        }
        let Some(last) = actual.last() else {
            continue;
        };
        if trailing_newline && !last.newline {
            continue;
        }
        let end = if trailing_newline { last.end } else { last.content_end };
        let overlaps = found.iter().any(|kept| kept.end > line.start && kept.start < end);
        if !overlaps {
            found.push(Span { start: line.start, end });
        }
    }
    found
}
