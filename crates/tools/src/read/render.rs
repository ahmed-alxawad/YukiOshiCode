//! The text the model reads for each kind of page, in the layout the tool has always shown.

use super::Content;
use super::listing::DirectoryPage;
use super::media::Media;
use super::text::{EXCERPT_CHARS, Oversized, TextPage};
use crate::output::{Attachment, ToolOutput};
use serde_json::json;

pub fn output(path: &str, offset: Option<i64>, content: Content) -> ToolOutput {
    match content {
        Content::Text(page) => {
            let truncated = page.next.is_some() || page.oversized.is_some();
            ToolOutput {
                text: text_page(path, offset, &page),
                files: Vec::new(),
                metadata: json!({"truncated": truncated}),
            }
        }
        Content::Directory(page) => ToolOutput {
            text: directory(path, offset, &page),
            files: Vec::new(),
            metadata: json!({"truncated": page.next.is_some()}),
        },
        Content::Media(media) => media_output(path, &media),
    }
}

fn media_output(path: &str, media: &Media) -> ToolOutput {
    ToolOutput {
        text: format!("{} read successfully: {path} [{}]", media.kind(), media.mime),
        files: vec![Attachment {
            uri: media.data_uri(),
            mime: media.mime.to_owned(),
            name: path.to_owned(),
        }],
        metadata: json!({"truncated": false}),
    }
}

fn text_page(path: &str, offset: Option<i64>, page: &TextPage) -> String {
    let start = page.first_line as i64;
    let past_end = offset.is_some_and(|asked| start < asked);
    let mut lines = Vec::new();
    match &page.oversized {
        Some(oversized) => oversized_lines(path, offset, past_end, oversized, &mut lines),
        None => {
            let total = start + page.lines.len() as i64 - 1;
            let mut header = if page.lines.is_empty() {
                format!("Read file {path}, 0 lines")
            } else {
                format!("Read file {path}, lines {start}-{total}")
            };
            if let (true, Some(asked)) = (past_end, offset) {
                header.push_str(&past_end_note(asked, total));
            }
            lines.push(header);
            lines.extend(
                page.lines
                    .iter()
                    .enumerate()
                    .map(|(index, line)| format!("{}: {line}", start + index as i64)),
            );
        }
    }
    if let Some(next) = page.next {
        lines.push(continue_note(next));
    }
    lines.join("\n")
}

fn oversized_lines(
    path: &str,
    offset: Option<i64>,
    past_end: bool,
    oversized: &Oversized,
    lines: &mut Vec<String>,
) {
    let line = oversized.line;
    let mut header = format!("Read file {path}, line {line}");
    if let (true, Some(asked)) = (past_end, offset) {
        header.push_str(&past_end_note(asked, line as i64));
    }
    lines.push(header);
    lines.push(format!(
        "{line}: [line {line} is {}; only its first {} characters are shown below]",
        size_label(oversized.bytes),
        group_thousands(EXCERPT_CHARS as u64)
    ));
    lines.push(oversized.excerpt.clone());
}

fn past_end_note(asked: i64, total: i64) -> String {
    let word = if total == 1 { "line" } else { "lines" };
    format!(" (offset {asked} is past the end; the file has {total} {word})")
}

fn directory(path: &str, offset: Option<i64>, page: &DirectoryPage) -> String {
    let start = match offset {
        None | Some(0) => 1,
        Some(value) => value,
    };
    let count = page.entries.len() as i64;
    let mut lines = vec![if page.entries.is_empty() {
        format!("Read directory {path}, 0 entries")
    } else {
        format!("Read directory {path}, entries {start}-{}", start + count - 1)
    }];
    lines.extend(page.entries.iter().cloned());
    if let Some(next) = page.next {
        lines.push(continue_note(next));
    }
    lines.join("\n")
}

fn continue_note(next: u64) -> String {
    format!("[Output truncated. Continue reading with offset: {next}]")
}

/// A byte count as the model reads it: whole kilobytes, or megabytes with one decimal place.
pub fn size_label(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        // `toFixed(1)` rounds a half up, and the exact value here is a count of tenths of a megabyte.
        let tenths = (bytes * 10 * 2 + MIB) / (2 * MIB);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// A number with a comma every three digits, as `toLocaleString("en-US")` writes it.
fn group_thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
