//! Reads the rows ripgrep prints: one path per line for glob, and one JSON event per line for grep.

use super::Failure;
use super::preview;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;

/// The most submatches counted for one line. Ripgrep can report far more on a generated line.
pub(crate) const MAX_SUBMATCHES: usize = 100;

/// One matching line. The path is relative to the folder the search ran in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub path: String,
    pub line: u64,
    pub text: String,
    pub submatch_count: usize,
}

/// A path as ripgrep prints it, with a leading `./` or `/` removed. Windows separators become `/`.
pub(crate) fn path(printed: &str) -> String {
    let slashed = if cfg!(windows) { printed.replace('\\', "/") } else { printed.to_owned() };
    let mut rest = slashed.as_str();
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    rest.trim_start_matches('/').to_owned()
}

/// Ripgrep writes text that is not UTF-8 as base64 under `bytes`, and other text under `text`. Text wins when both
/// are present. Plain optional fields are used: an untagged enum would buffer each value before it chooses.
#[derive(Deserialize)]
struct RawText {
    text: Option<String>,
    bytes: Option<String>,
}

/// The data of one match. The offsets and the submatch positions are checked by decoding and not kept.
#[derive(Deserialize)]
struct RawMatch {
    path: RawText,
    lines: RawText,
    line_number: u64,
    #[serde(rename = "absolute_offset")]
    _offset: u64,
    submatches: Vec<RawSubmatch>,
}

#[derive(Deserialize)]
struct RawSubmatch {
    #[serde(rename = "match")]
    _matched: RawText,
    #[serde(rename = "start")]
    _start: u64,
    #[serde(rename = "end")]
    _end: u64,
}

/// The `type` of an event. The other fields are skipped without being read, which is much cheaper than decoding.
#[derive(Deserialize)]
struct Kind {
    #[serde(rename = "type")]
    kind: String,
}

/// A `match` event and its data.
#[derive(Deserialize)]
struct MatchEvent {
    data: RawMatch,
}

/// One line of a grep run. Only `match` events give a row; everything else ripgrep prints is skipped.
pub(crate) fn grep_row(line: &str) -> Result<Option<Row>, Failure> {
    match serde_json::from_str::<Kind>(line) {
        Ok(Kind { kind }) if kind == "match" => {
            let event: MatchEvent = serde_json::from_str(line).map_err(|_| Failure::Other)?;
            build(event.data).map(Some).ok_or(Failure::Other)
        }
        Ok(_) => Ok(None),
        Err(_) => skip_or_fail(line),
    }
}

/// A line whose `type` cannot be read. Invalid JSON is an error; JSON of another shape is skipped, as the
/// TypeScript decoder skips it, unless it is a match whose fields are wrong.
fn skip_or_fail(line: &str) -> Result<Option<Row>, Failure> {
    let value: Value = serde_json::from_str(line).map_err(|_| Failure::Other)?;
    match value.get("type") {
        Some(Value::String(kind)) if kind == "match" => Err(Failure::Other),
        _ => Ok(None),
    }
}

fn build(data: RawMatch) -> Option<Row> {
    if data.line_number == 0 {
        return None;
    }
    let first_start = data.submatches.first().map_or(0, |submatch| submatch._start);
    let text = raw_line(&data.lines, first_start)?;
    let path = path(&raw_plain(&data.path)?);
    let submatch_count = data.submatches.len().min(MAX_SUBMATCHES);
    Some(Row { path, line: data.line_number, text, submatch_count })
}

/// The text of a path, with bad bytes as U+FFFD.
fn raw_plain(value: &RawText) -> Option<String> {
    match (&value.text, &value.bytes) {
        (Some(text), _) => Some(text.clone()),
        (None, Some(bytes)) => {
            let raw = STANDARD.decode(bytes).ok()?;
            Some(String::from_utf8_lossy(&raw).into_owned())
        }
        (None, None) => None,
    }
}

/// The preview of a matching line, shortened around the first submatch when it is long.
fn raw_line(value: &RawText, first_start: u64) -> Option<String> {
    let at = usize::try_from(first_start).unwrap_or(usize::MAX);
    match (&value.text, &value.bytes) {
        (Some(text), _) => Some(preview::text(text, at)),
        (None, Some(bytes)) => preview::bytes(bytes, at),
        (None, None) => None,
    }
}
