//! The diff of one planned change, as the question and the result show it.

use super::js::{is_js_space, trim};
use super::plan::Change;
use crate::diff::{self, FileDiff};

/// The diff of a change. The header names the file as it was typed in the project; the `file` field names the
/// place the change ends at, which is the destination of a move. `after` replaces the planned text when a
/// formatter has changed the file.
pub fn patch_file(change: &Change, after: Option<&str>) -> FileDiff {
    let absolute = change.target().absolute.display().to_string();
    let after = after.unwrap_or_else(|| change.after());
    let mut diff = diff::file_diff(&absolute, change.before(), after, change.status());
    diff.file = change.written().resource.clone();
    diff.patch = trim_diff(&diff.patch);
    diff
}

fn is_change_line(line: &str) -> bool {
    (line.starts_with('+') || line.starts_with('-') || line.starts_with(' '))
        && !line.starts_with("---")
        && !line.starts_with("+++")
}

/// Removes the indentation that every changed line shares, so that a block added at depth three shows from
/// column zero. Header lines and context lines of unchanged text are left as they are when nothing is shared.
pub fn trim_diff(diff: &str) -> String {
    let lines: Vec<&str> = diff.split('\n').collect();
    if !lines.iter().any(|line| is_change_line(line)) {
        return diff.to_owned();
    }
    let Some(indent) = shared_indent(&lines) else {
        return diff.to_owned();
    };
    if indent == 0 {
        return diff.to_owned();
    }
    lines
        .iter()
        .map(|line| {
            if !is_change_line(line) {
                return (*line).to_owned();
            }
            let (sign, rest) = line.split_at(1);
            let cut = rest.char_indices().nth(indent).map_or(rest.len(), |(offset, _)| offset);
            format!("{sign}{}", &rest[cut..])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The fewest leading spaces of a changed line, ignoring blank lines. `None` when no line has text.
fn shared_indent(lines: &[&str]) -> Option<usize> {
    lines
        .iter()
        .filter(|line| is_change_line(line))
        .filter_map(|line| {
            let value = &line[1..];
            if trim(value).is_empty() {
                return None;
            }
            Some(value.chars().take_while(|c| is_js_space(*c)).count())
        })
        .min()
}
