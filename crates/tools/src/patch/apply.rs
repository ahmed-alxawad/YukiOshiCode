//! Applies the chunks of an update to a file's text. Each chunk is looked for after the one before it, first
//! exactly, then ignoring trailing spaces, then ignoring all surrounding spaces, then ignoring typographic
//! differences. The search is one pass over the lines per comparison, so an ordinary patch costs about one
//! scan of the file.

use super::js::{fold, trim, trim_end};
use super::parse::Chunk;
use crate::file;

/// The updated text, with the byte order mark kept exactly when the file had one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub content: String,
    pub bom: bool,
}

/// One change to the lines: replace `remove` lines at `start` with `insert`.
struct Replacement<'a> {
    start: usize,
    remove: usize,
    insert: &'a [String],
}

/// Applies the chunks in order. Errors are the messages the TypeScript tool gives.
pub fn derive(path: &str, chunks: &[Chunk], original: &str) -> Result<Derived, String> {
    let (source_bom, text) = file::split_bom(original);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let replacements = compute_replacements(&lines, path, chunks)?;
    let content = render(&lines, &replacements)?;
    let (next_bom, stripped) = file::split_bom(&content);
    Ok(Derived { content: stripped.to_owned(), bom: source_bom || next_bom })
}

/// Writes the lines with each replacement in place. Every line is followed by a line feed, which restores the
/// newline the split removed.
fn render(lines: &[&str], replacements: &[Replacement<'_>]) -> Result<String, String> {
    let mut out = String::with_capacity(lines.iter().map(|line| line.len() + 1).sum());
    let mut cursor = 0;
    for replacement in replacements {
        let Some(before) = lines.get(cursor..replacement.start) else {
            return Err("Failed to apply the update: its changes overlap".to_owned());
        };
        for line in before {
            push_line(&mut out, line);
        }
        for line in replacement.insert {
            push_line(&mut out, line);
        }
        cursor = replacement.start + replacement.remove;
    }
    for line in lines.get(cursor..).unwrap_or(&[]) {
        push_line(&mut out, line);
    }
    Ok(out)
}

fn push_line(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

fn compute_replacements<'a>(
    lines: &[&str],
    path: &str,
    chunks: &'a [Chunk],
) -> Result<Vec<Replacement<'a>>, String> {
    let mut replacements = Vec::new();
    let mut line_index = 0;
    for chunk in chunks {
        if let Some(context) = chunk.change_context.as_deref().filter(|text| !text.is_empty()) {
            let found = seek(lines, &[context], line_index, false)
                .ok_or_else(|| format!("Failed to find context '{context}' in {path}"))?;
            line_index = found + 1;
        }
        if chunk.old_lines.is_empty() {
            replacements.push(Replacement {
                start: lines.len(),
                remove: 0,
                insert: &chunk.new_lines,
            });
            continue;
        }
        let (old, new, found) = locate(lines, chunk, line_index);
        let start = match found {
            Some(start) => start,
            None => return Err(missing_message(path, chunk)),
        };
        replacements.push(Replacement { start, remove: old.len(), insert: new });
        line_index = start + old.len();
    }
    replacements.sort_by_key(|replacement| replacement.start);
    Ok(replacements)
}

/// Finds a chunk's old lines. A trailing blank line that is not in the file is dropped from both sides, so that
/// a patch that ends with an empty context line still applies.
fn locate<'a>(
    lines: &[&str],
    chunk: &'a Chunk,
    line_index: usize,
) -> (&'a [String], &'a [String], Option<usize>) {
    let mut old: &[String] = &chunk.old_lines;
    let mut new: &[String] = &chunk.new_lines;
    let mut found = seek(lines, old, line_index, chunk.end_of_file);
    if found.is_none() && old.last().is_some_and(String::is_empty) {
        old = &old[..old.len() - 1];
        if new.last().is_some_and(String::is_empty) {
            new = &new[..new.len() - 1];
        }
        found = seek(lines, old, line_index, chunk.end_of_file);
    }
    (old, new, found)
}

fn missing_message(path: &str, chunk: &Chunk) -> String {
    if chunk.old_lines.iter().all(String::is_empty) {
        let expected = match chunk.old_lines.len() {
            1 => "an expected blank line".to_owned(),
            count => format!("{count} consecutive blank lines"),
        };
        return format!("Failed to find {expected} in {path}");
    }
    format!("Failed to find expected lines in {path}:\n{}", chunk.old_lines.join("\n"))
}

/// The first place at or after `start` where the pattern matches, comparing with each rule in turn. With
/// `eof` the pattern must end the file.
fn seek(lines: &[&str], pattern: &[impl AsRef<str>], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() || pattern.len() > lines.len() {
        return None;
    }
    let last = lines.len() - pattern.len();
    let offsets = if eof {
        if last < start {
            return None;
        }
        last..=last
    } else {
        start..=last
    };
    for compare in [exact as Compare, rstrip, trim_both] {
        if let Some(found) =
            offsets.clone().find(|offset| matches(lines, pattern, *offset, compare))
        {
            return Some(found);
        }
    }
    // The pattern is folded once; a file line is folded only when it is not plain ASCII, where folding changes nothing.
    let folded: Vec<String> = pattern.iter().map(|line| fold(trim(line.as_ref()))).collect();
    offsets.into_iter().find(|offset| {
        folded.iter().enumerate().all(|(index, line)| folded_equal(lines[offset + index], line))
    })
}

type Compare = fn(&str, &str) -> bool;

fn matches(lines: &[&str], pattern: &[impl AsRef<str>], offset: usize, compare: Compare) -> bool {
    pattern.iter().enumerate().all(|(index, line)| compare(lines[offset + index], line.as_ref()))
}

fn exact(file_line: &str, pattern: &str) -> bool {
    file_line == pattern
}

fn rstrip(file_line: &str, pattern: &str) -> bool {
    trim_end(file_line) == trim_end(pattern)
}

fn trim_both(file_line: &str, pattern: &str) -> bool {
    trim(file_line) == trim(pattern)
}

/// Whether a file line equals a pattern line that was already folded and trimmed.
fn folded_equal(file_line: &str, folded_pattern: &str) -> bool {
    let line = trim(file_line);
    if line.is_ascii() { line == folded_pattern } else { fold(line) == folded_pattern }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(old: &[&str], new: &[&str]) -> Chunk {
        Chunk {
            old_lines: old.iter().map(|line| (*line).to_owned()).collect(),
            new_lines: new.iter().map(|line| (*line).to_owned()).collect(),
            change_context: None,
            end_of_file: false,
        }
    }

    #[test]
    fn replaces_a_line_and_keeps_the_final_newline() {
        let derived =
            derive("a.txt", &[chunk(&["two"], &["TWO"])], "one\ntwo\nthree\n").expect("applies");
        assert_eq!(derived.content, "one\nTWO\nthree\n");
        assert!(!derived.bom);
    }

    #[test]
    fn a_missing_line_is_reported_with_the_path() {
        let error = derive("a.txt", &[chunk(&["missing"], &["x"])], "one\n").expect_err("fails");
        assert_eq!(error, "Failed to find expected lines in a.txt:\nmissing");
    }

    #[test]
    fn a_byte_order_mark_is_kept_once() {
        let derived =
            derive("a.txt", &[chunk(&["two"], &["TWO"])], "\u{feff}one\ntwo\n").expect("applies");
        assert_eq!(derived.content, "one\nTWO\n");
        assert!(derived.bom);
    }

    #[test]
    fn typographic_quotes_match_straight_quotes() {
        let derived =
            derive("q.txt", &[chunk(&["say \"hi\""], &["ok"])], "say \u{201c}hi\u{201d}\n")
                .expect("applies");
        assert_eq!(derived.content, "ok\n");
    }
}
