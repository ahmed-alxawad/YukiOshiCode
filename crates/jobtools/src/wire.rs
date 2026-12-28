//! Reading one line of JSON-RPC with a size limit, shared by the MCP server and the client.

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// The longest request line the backend and the MCP server accept. It holds a task of the longest
/// allowed length even when every character takes its longest JSON escape.
pub const MAX_REQUEST: usize = 256 * 1024;

pub enum Line {
    Text(String),
    TooLong,
    End,
}

/// Reads one line, but never keeps more than `max` bytes of it. A longer line is read to its end
/// and reported as `TooLong`, so the next line still comes out right.
pub async fn read_bounded<R: AsyncBufRead + Unpin>(
    input: &mut R,
    max: usize,
) -> std::io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buffer = input.fill_buf().await?;
        if buffer.is_empty() {
            return Ok(if line.is_empty() && !too_long { Line::End } else { Line::TooLong });
        }
        let (used, done) = match buffer.iter().position(|byte| *byte == b'\n') {
            Some(at) => (at + 1, true),
            None => (buffer.len(), false),
        };
        if !too_long {
            let room = max.saturating_sub(line.len());
            line.extend_from_slice(&buffer[..used.min(room)]);
            too_long = used > room;
        }
        input.consume(used);
        if done {
            break;
        }
    }
    if too_long {
        return Ok(Line::TooLong);
    }
    Ok(Line::Text(String::from_utf8_lossy(&line).trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_task_of_the_longest_allowed_size_fits_one_request() {
        // 20,000 characters of the longest JSON escape (six bytes each) is the worst case that
        // a task of the allowed length can take on the wire.
        let task = "\\u0001".repeat(20_000);
        let line = format!("{{\"task\":\"{task}\"}}\n");
        let mut input = line.as_bytes();
        assert!(matches!(read_bounded(&mut input, MAX_REQUEST).await, Ok(Line::Text(_))));
    }
}
