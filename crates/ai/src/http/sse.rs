//! Incremental Server-Sent Events decoder, fed with byte chunks as they arrive.
//!
//! Follows the parser the TypeScript framing uses: lines end in CR, LF or CRLF, a blank line
//! ends an event, and only `data` and `event` fields matter here. Every byte is looked at once:
//! a chunk is scanned from its start only, and a line is kept until its terminator arrives.

use std::collections::BTreeSet;

use thiserror::Error;

/// The largest pending event the TypeScript parser accepts by default.
pub const MAX_EVENT_BYTES: usize = 10 * 1024 * 1024;

const BOM: &[u8] = "\u{feff}".as_bytes();
const DEFAULT_EVENT: &str = "message";
const DONE: &str = "[DONE]";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SseError {
    #[error("Pending SSE event exceeded the maximum size of {0}")]
    EventTooLarge(usize),
}

/// Which events reach the protocol. The defaults drop `[DONE]`, as the default framing does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseFilter {
    /// Keep the `[DONE]` sentinel for protocols that use it as their stream boundary.
    pub keep_done: bool,
    /// Only events with these names; `None` keeps every name.
    pub events: Option<BTreeSet<String>>,
}

/// The fields of the event being read.
#[derive(Debug, Default)]
struct PendingEvent {
    name: Option<String>,
    /// Each `data` line followed by a newline, as the event's payload is built.
    data: String,
}

/// Turns SSE bytes into the `data` payloads of the events that pass the filter.
#[derive(Debug)]
pub struct SseDecoder {
    filter: SseFilter,
    max_event_bytes: usize,
    /// The unterminated line, kept between chunks.
    line: Vec<u8>,
    event: PendingEvent,
    /// The last byte of the previous chunk was a CR, so a LF at the next start is part of it.
    skip_lf: bool,
    started: bool,
}

impl SseDecoder {
    pub fn new(filter: SseFilter) -> Self {
        Self {
            filter,
            max_event_bytes: MAX_EVENT_BYTES,
            line: Vec::new(),
            event: PendingEvent::default(),
            skip_lf: false,
            started: false,
        }
    }

    /// Changes the largest pending event; the default is [`MAX_EVENT_BYTES`].
    pub fn with_max_event_bytes(mut self, max_event_bytes: usize) -> Self {
        self.max_event_bytes = max_event_bytes;
        self
    }

    /// Reads one chunk, pushing the payloads of the events it completes onto `out`.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<String>) -> Result<(), SseError> {
        let mut rest = chunk;
        while !rest.is_empty() {
            if self.skip_lf {
                self.skip_lf = false;
                if rest[0] == b'\n' {
                    rest = &rest[1..];
                    continue;
                }
            }
            match rest.iter().position(|&byte| byte == b'\r' || byte == b'\n') {
                None => {
                    self.line.extend_from_slice(rest);
                    self.check_size()?;
                    break;
                }
                Some(at) => {
                    self.line.extend_from_slice(&rest[..at]);
                    self.check_size()?;
                    self.skip_lf = rest[at] == b'\r';
                    self.finish_line(out);
                    rest = &rest[at + 1..];
                }
            }
        }
        self.check_size()
    }

    fn finish_line(&mut self, out: &mut Vec<String>) {
        let mut line: &[u8] = &self.line;
        if !self.started {
            self.started = true;
            line = line.strip_prefix(BOM).unwrap_or(line);
        }
        if line.is_empty() {
            dispatch(&mut self.event, &self.filter, out);
        } else {
            apply_field(&mut self.event, &String::from_utf8_lossy(line));
        }
        self.line.clear();
    }

    /// The pending bytes count against the limit, as the TypeScript parser counts them. This runs
    /// as each line's bytes arrive, because a complete event is dispatched within the same feed.
    fn check_size(&mut self) -> Result<(), SseError> {
        if self.line.len() + self.event.data.len() <= self.max_event_bytes {
            return Ok(());
        }
        let limit = self.max_event_bytes;
        self.line.clear();
        self.event = PendingEvent::default();
        self.skip_lf = false;
        Err(SseError::EventTooLarge(limit))
    }
}

/// Sets the field a line names. Lines without a colon name a field with an empty value; a space
/// after the colon is not part of the value.
fn apply_field(event: &mut PendingEvent, line: &str) {
    let (field, value) = match line.find(':') {
        Some(colon) => {
            let after = &line[colon + 1..];
            (&line[..colon], after.strip_prefix(' ').unwrap_or(after))
        }
        None => (line, ""),
    };
    match field {
        "data" => {
            event.data.push_str(value);
            event.data.push('\n');
        }
        "event" => event.name = Some(value.to_owned()),
        _ => {}
    }
}

/// Ends the pending event: an event with no data is dropped, and so is one the filter refuses.
fn dispatch(event: &mut PendingEvent, filter: &SseFilter, out: &mut Vec<String>) {
    let name = event.name.take();
    let mut data = std::mem::take(&mut event.data);
    if data.is_empty() {
        return;
    }
    data.pop();
    if passes(name.as_deref(), &data, filter) {
        out.push(data);
    }
}

/// The filter of `framing.ts`: empty payloads and the `null` and keepalive frames are dropped,
/// and `[DONE]` only where the protocol keeps it.
fn passes(name: Option<&str>, data: &str, filter: &SseFilter) -> bool {
    let name = name.filter(|name| !name.is_empty()).unwrap_or(DEFAULT_EVENT);
    if filter.events.as_ref().is_some_and(|events| !events.contains(name)) {
        return false;
    }
    let done_kept = filter.keep_done || (filter.events.is_some() && name != DEFAULT_EVENT);
    !data.is_empty() && data != "null" && data != ": keepalive" && (data != DONE || done_kept)
}

/// Every payload of a whole body, for callers that hold all of it.
pub fn data_events(body: &[u8], filter: &SseFilter) -> Result<Vec<String>, SseError> {
    let mut decoder = SseDecoder::new(filter.clone());
    let mut out = Vec::new();
    decoder.feed(body, &mut out)?;
    Ok(out)
}
