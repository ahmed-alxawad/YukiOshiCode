//! The patch envelope and its hunks. Parsing reads text only; nothing is looked up on disk.

use super::js::{is_js_space, trim, trim_end};
use std::fmt;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File: ";
const DELETE: &str = "*** Delete File: ";
const UPDATE: &str = "*** Update File: ";
const MOVE: &str = "*** Move to:";
const EOF_MARK: &str = "*** End of File";
const ENVIRONMENT: &str = "*** Environment ID:";
const VALID_HEADERS: &str = "Valid hunk headers: '*** Add File: {path}', '*** Delete File: {path}', '*** Update File: {path}'";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hunk {
    Add { path: String, contents: String },
    Delete { path: String },
    Update { path: String, move_path: Option<String>, chunks: Vec<Chunk> },
}

impl Hunk {
    pub fn path(&self) -> &str {
        match self {
            Hunk::Add { path, .. } | Hunk::Delete { path } | Hunk::Update { path, .. } => path,
        }
    }
}

/// One block of an update: the lines it looks for, the lines it writes in their place, and an optional line to
/// search after and an end-of-file flag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chunk {
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
    pub change_context: Option<String>,
    pub end_of_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The first or last line of the envelope is not the marker it must be.
    Boundary { first: bool },
    /// A hunk line is wrong. `reason` is the message when there is one; otherwise the line is not a header.
    Hunk { line: String, line_number: usize, reason: Option<String> },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Boundary { first } => {
                let (which, marker) = if *first { ("first", BEGIN) } else { ("last", END) };
                write!(f, "The {which} line of the patch must be '{marker}'")
            }
            ParseError::Hunk { line_number, reason: Some(reason), .. } => {
                write!(f, "Invalid hunk at line {line_number}: {reason}")
            }
            ParseError::Hunk { line, line_number, reason: None } => {
                write!(
                    f,
                    "Invalid hunk at line {line_number}: '{line}' is not a valid hunk header. {VALID_HEADERS}"
                )
            }
        }
    }
}

fn hunk_error(line: &str, line_number: usize, reason: Option<String>) -> ParseError {
    ParseError::Hunk { line: line.to_owned(), line_number, reason }
}

fn is_boundary(line: &str) -> bool {
    line == END || line.starts_with(ADD) || line.starts_with(DELETE) || line.starts_with(UPDATE)
}

fn unexpected_line(line: &str) -> String {
    format!(
        "Unexpected line found in update hunk: '{line}'. Every line should start with ' ' (context line), '+' (added line), or '-' (removed line)"
    )
}

fn expected_marker(line: &str) -> String {
    format!("Expected update hunk to start with a @@ context marker, got: '{line}'")
}

/// Splits the patch into its hunks. Errors name the line, as the TypeScript parser does.
pub fn parse(patch_text: &str) -> Result<Vec<Hunk>, ParseError> {
    let body = strip_heredoc(trim(patch_text));
    let lines: Vec<&str> =
        body.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    if trim(lines[0]) != BEGIN {
        return Err(ParseError::Boundary { first: true });
    }
    let end = match lines.last() {
        Some(last) if trim(last) == END => lines.len() - 1,
        _ => return Err(ParseError::Boundary { first: false }),
    };
    if end == 0 {
        return Err(ParseError::Boundary { first: false });
    }
    let mut hunks = Vec::new();
    let mut index = 1;
    while index < end {
        let header = trim(lines[index]);
        if index == 1 && is_environment_line(header) {
            index += 1;
            continue;
        }
        if let Some(raw) = header.strip_prefix(ADD) {
            let path = trim(raw).to_owned();
            let (contents, next) = parse_add(&lines, index + 1, end, &path)?;
            hunks.push(Hunk::Add { path, contents });
            index = next;
        } else if let Some(raw) = header.strip_prefix(DELETE) {
            let path = trim(raw).to_owned();
            check_delete_body(&lines, index, end, &path)?;
            hunks.push(Hunk::Delete { path });
            index += 1;
        } else if let Some(raw) = header.strip_prefix(UPDATE) {
            let path = trim(raw).to_owned();
            let (move_path, first_body) = parse_move(&lines, index + 1, &path)?;
            let (chunks, next) = parse_update(&lines, first_body, end, &path, index)?;
            hunks.push(Hunk::Update { path, move_path, chunks });
            index = next;
        } else {
            return Err(hunk_error(header, index + 1, None));
        }
    }
    Ok(hunks)
}

fn is_environment_line(header: &str) -> bool {
    header.strip_prefix(ENVIRONMENT).is_some_and(|rest| !trim(rest).is_empty())
}

/// A delete hunk has no body. A following hunk header is fine; any other line is an error.
fn check_delete_body(
    lines: &[&str],
    index: usize,
    end: usize,
    path: &str,
) -> Result<(), ParseError> {
    if index + 1 >= end {
        return Ok(());
    }
    let Some(next) = lines.get(index + 1).map(|line| trim(line)) else {
        return Ok(());
    };
    if is_boundary(next) {
        return Ok(());
    }
    if next.starts_with("*** ") {
        return Err(hunk_error(next, index + 2, None));
    }
    let reason = format!(
        "Unexpected line after Delete File '{path}': '{next}'. Delete hunks do not contain body lines"
    );
    Err(hunk_error(next, index + 2, Some(reason)))
}

/// Skips end-of-file markers that come straight after the header, then reads an optional move destination.
/// Returns the destination and the index where the update body starts.
fn parse_move(
    lines: &[&str],
    start: usize,
    path: &str,
) -> Result<(Option<String>, usize), ParseError> {
    let mut next = start;
    while lines.get(next).is_some_and(|line| trim_end(line) == EOF_MARK) {
        next += 1;
    }
    let Some(line) = lines.get(next).map(|line| trim_end(line)) else {
        return Ok((None, next));
    };
    if line != MOVE && !line.starts_with("*** Move to: ") {
        return Ok((None, next));
    }
    let destination = trim(line.strip_prefix(MOVE).unwrap_or("")).to_owned();
    if destination.is_empty() {
        let reason = format!("Move destination for '{path}' must not be empty");
        return Err(hunk_error(trim(lines[next]), next + 1, Some(reason)));
    }
    Ok((Some(destination), next + 1))
}

fn parse_add(
    lines: &[&str],
    start: usize,
    end: usize,
    path: &str,
) -> Result<(String, usize), ParseError> {
    let mut contents = String::new();
    let mut index = start;
    while index < end && !is_boundary(trim(lines[index])) {
        let raw = lines[index];
        let Some(text) = raw.strip_prefix('+') else {
            let line = trim(raw);
            let reason = format!(
                "Invalid Add File line for '{path}': expected a line starting with '+', got '{line}'"
            );
            return Err(hunk_error(line, index + 1, Some(reason)));
        };
        contents.push_str(text);
        contents.push('\n');
        index += 1;
    }
    Ok((contents, index))
}

/// Builds the chunks of an update. `hunk` is the header line, for the message when there is nothing to change.
fn parse_update(
    lines: &[&str],
    start: usize,
    end: usize,
    path: &str,
    hunk: usize,
) -> Result<(Vec<Chunk>, usize), ParseError> {
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut index = start;
    let mut after_eof = false;
    while index < end {
        let line = lines[index];
        let update_line = trim_end(line);
        if after_eof {
            if update_line.is_empty() {
                index += 1;
                continue;
            }
            if update_line == "@@" || update_line.starts_with("@@ ") {
                after_eof = false;
            } else if is_boundary(update_line) {
                break;
            } else {
                return Err(hunk_error(line, index + 1, Some(expected_marker(line))));
            }
        }
        if update_line == EOF_MARK {
            if chunks.last().is_some_and(is_empty_chunk) {
                let reason = "Update hunk does not contain any lines".to_owned();
                return Err(hunk_error(update_line, index + 1, Some(reason)));
            }
            if let Some(chunk) = chunks.last_mut() {
                chunk.end_of_file = true;
                after_eof = true;
            }
            index += 1;
            continue;
        }
        if is_boundary(update_line) {
            break;
        }
        if update_line == "@@" || update_line.starts_with("@@ ") {
            if chunks.last().is_some_and(is_empty_chunk) {
                return Err(hunk_error(line, index + 1, Some(unexpected_line(line))));
            }
            let change_context =
                (update_line != "@@").then(|| update_line["@@ ".len()..].to_owned());
            chunks.push(Chunk { change_context, ..Chunk::default() });
            index += 1;
            continue;
        }
        if chunks.is_empty() {
            chunks.push(Chunk::default());
        }
        push_body_line(chunks.last_mut(), line, index)?;
        index += 1;
    }
    finish_update(&chunks, lines, index, path, hunk).map(|()| (chunks, index))
}

fn is_empty_chunk(chunk: &Chunk) -> bool {
    chunk.old_lines.is_empty() && chunk.new_lines.is_empty()
}

/// Adds one body line to the current chunk: ` ` keeps the line, `-` removes it, `+` adds it.
fn push_body_line(chunk: Option<&mut Chunk>, line: &str, index: usize) -> Result<(), ParseError> {
    let Some(chunk) = chunk else {
        return Ok(());
    };
    if line.is_empty() {
        chunk.old_lines.push(String::new());
        chunk.new_lines.push(String::new());
    } else if let Some(text) = line.strip_prefix(' ') {
        chunk.old_lines.push(text.to_owned());
        chunk.new_lines.push(text.to_owned());
    } else if let Some(text) = line.strip_prefix('-') {
        chunk.old_lines.push(text.to_owned());
    } else if let Some(text) = line.strip_prefix('+') {
        chunk.new_lines.push(text.to_owned());
    } else {
        let populated = !is_empty_chunk(chunk);
        let reason = if populated { expected_marker(line) } else { unexpected_line(line) };
        return Err(hunk_error(line, index + 1, Some(reason)));
    }
    Ok(())
}

/// Checks that an update has at least one change, and that its last block is not empty.
fn finish_update(
    chunks: &[Chunk],
    lines: &[&str],
    index: usize,
    path: &str,
    hunk: usize,
) -> Result<(), ParseError> {
    if chunks.is_empty() {
        let reason = format!("Update file hunk for path '{path}' is empty");
        return Err(hunk_error(trim(lines[hunk]), hunk + 1, Some(reason)));
    }
    if chunks.last().is_some_and(is_empty_chunk) {
        let line = trim(lines[index]);
        let reason = if line == END {
            "Update hunk does not contain any lines".to_owned()
        } else {
            unexpected_line(line)
        };
        return Err(hunk_error(line, index + 1, Some(reason)));
    }
    Ok(())
}

/// Removes a heredoc wrapper such as `cat <<'EOF'` ... `EOF`, as the TypeScript parser does, and returns the
/// text inside it. Text without the wrapper is returned unchanged.
fn strip_heredoc(input: &str) -> &str {
    heredoc_body(input).unwrap_or(input)
}

fn heredoc_body(input: &str) -> Option<&str> {
    let mut rest = input;
    if let Some(after) = rest.strip_prefix("cat") {
        let trimmed = after.trim_start_matches(is_js_space);
        if trimmed.len() == after.len() {
            return None;
        }
        rest = trimmed;
    }
    let rest = rest.strip_prefix("<<")?;
    let quote = rest.chars().next().filter(|c| *c == '\'' || *c == '"');
    let after_quote = if quote.is_some() { &rest[1..] } else { rest };
    let word_len =
        after_quote.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
    if word_len == 0 {
        return None;
    }
    let word = &after_quote[..word_len];
    let mut after_word = &after_quote[word_len..];
    if let Some(quote) = quote {
        after_word = after_word.strip_prefix(quote)?;
    }
    if !input.ends_with(word) || input.len() < word.len() + 1 {
        return None;
    }
    let terminal = input.len() - word.len() - 1;
    if input.as_bytes()[terminal] != b'\n' {
        return None;
    }
    let run_offset = input.len() - after_word.len();
    let run_len: usize =
        after_word.chars().take_while(|c| is_js_space(*c)).map(char::len_utf8).sum();
    let run = &after_word[..run_len];
    run.char_indices()
        .rev()
        .filter(|(_, c)| *c == '\n')
        .map(|(offset, _)| run_offset + offset)
        .find(|position| *position < terminal)
        .map(|position| &input[position + 1..terminal])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heredoc_body_is_the_text_between_the_markers() {
        assert_eq!(strip_heredoc("<<'EOF'\nbody\nEOF"), "body");
        assert_eq!(strip_heredoc("cat <<\"X\"\n\nbody\nX"), "body");
        assert_eq!(strip_heredoc("<<EOF\nEOF"), "<<EOF\nEOF");
        assert_eq!(strip_heredoc("<<'EOF\nbody\nEOF"), "<<'EOF\nbody\nEOF");
    }
}
