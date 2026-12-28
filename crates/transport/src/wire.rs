//! Reads and writes the lines of the protocol: one JSON object per line.

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// The longest line a client may send. Longer lines are refused, so one client cannot fill memory.
pub const MAX_LINE: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum ReadLine {
    /// One line without its line break.
    Line(Vec<u8>),
    /// The line is longer than `MAX_LINE`. The rest of it is not read.
    TooLong,
    /// The stream ended.
    Eof,
}

/// Reads one line. It stops collecting at `MAX_LINE`, so an endless line never grows the buffer.
pub async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<ReadLine> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(if line.is_empty() { ReadLine::Eof } else { finish(line) });
        }
        let (take, complete) = match available.iter().position(|&byte| byte == b'\n') {
            Some(end) => (end, true),
            None => (available.len(), false),
        };
        if line.len() + take > MAX_LINE {
            return Ok(ReadLine::TooLong);
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(if complete { take + 1 } else { take });
        if complete {
            return Ok(finish(line));
        }
    }
}

fn finish(mut line: Vec<u8>) -> ReadLine {
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    ReadLine::Line(line)
}

/// Encodes one message with its line break. A `Value` always serializes, so the fallback is
/// only there to avoid a panic.
pub fn encode(message: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(message).unwrap_or_else(|_| b"null".to_vec());
    bytes.push(b'\n');
    bytes
}
