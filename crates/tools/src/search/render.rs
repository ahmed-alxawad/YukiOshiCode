//! The model text of the two search tools: one path per line for glob, and grouped matches for grep, cut to the
//! output byte limit at whole matches.

use super::parse::{MAX_SUBMATCHES, Row};
use super::preview::MAX_LINE_UNITS;
use super::truncation_notice;
use crate::output::ToolOutput;
use std::path::Path;

/// The byte limit of a tool's output the model receives; a match that would pass it is left out.
pub(crate) const MAX_BYTES: usize = 50 * 1024;

/// The text of a glob result. `paths` are absolute, one per file.
pub(crate) fn glob_text(paths: &[String], truncated: bool) -> String {
    let mut lines: Vec<String> =
        if paths.is_empty() { vec!["No files found".to_owned()] } else { paths.to_vec() };
    if truncated {
        lines.push(String::new());
        lines.push(truncation_notice(paths.len()));
    }
    lines.join("\n")
}

/// The text of a grep result, and whether it was cut. `matches` pair each row with its absolute file path.
pub(crate) fn grep_text(matches: &[(String, Row)], truncated: bool) -> (String, bool) {
    let mut lines = vec![if matches.is_empty() {
        "No matches found".to_owned()
    } else {
        format!("Found {} matches", matches.len())
    }];
    let notice_bytes = "\n\n".len() + truncation_notice(matches.len()).len();
    let budget = MAX_BYTES.saturating_sub(notice_bytes);
    let mut bytes = lines[0].len();
    let mut current: Option<&str> = None;
    let mut shown = 0;
    for (path, row) in matches {
        let mut block = Vec::new();
        if current != Some(path.as_str()) {
            if current.is_some() {
                block.push(String::new());
            }
            block.push(format!("{path}:"));
        }
        block.push(format!("  Line {}{}: {}", row.line, note(row), row.text));
        let size: usize = block.iter().map(|line| line.len() + 1).sum();
        if bytes + size > budget {
            break;
        }
        bytes += size;
        lines.extend(block);
        current = Some(path.as_str());
        shown += 1;
    }
    let cut = truncated || shown < matches.len();
    if cut {
        lines.push(String::new());
        lines.push(truncation_notice(shown));
    }
    (lines.join("\n"), cut)
}

/// Says that a long line shows only its first match when it has several.
fn note(row: &Row) -> String {
    let count = row.submatch_count;
    if count < 2 || row.text.encode_utf16().count() <= MAX_LINE_UNITS {
        return String::new();
    }
    let shown =
        if count < MAX_SUBMATCHES { count.to_string() } else { format!("{MAX_SUBMATCHES}+") };
    format!(" ({shown} matches, showing the first)")
}

/// The tool output with its text and its metadata.
pub(crate) fn output(text: String, metadata: serde_json::Value) -> ToolOutput {
    let mut output = ToolOutput::text(text);
    output.metadata = metadata;
    output
}

/// A path as the model reads it.
pub(crate) fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
