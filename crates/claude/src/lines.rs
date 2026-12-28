//! Reads one line at a time with a size limit, so that a line without an end cannot fill memory.

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Longest line taken from Claude Code. The largest recorded message, the initialize response,
/// is about 60 KiB.
pub(crate) const MAX_LINE: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Text(String),
    /// A line longer than the limit. It was skipped up to its end.
    TooLong,
    End,
}

pub(crate) async fn next_line<R>(reader: &mut R, limit: usize) -> std::io::Result<Line>
where
    R: AsyncBufRead + Unpin,
{
    let mut buf = Vec::new();
    let mut skipping = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(match (skipping, buf.is_empty()) {
                (true, _) => Line::TooLong,
                (false, true) => Line::End,
                (false, false) => Line::Text(decode(&buf)),
            });
        }
        let (take, complete) = match available.iter().position(|byte| *byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if !skipping {
            if buf.len() + take > limit {
                skipping = true;
                buf = Vec::new();
            } else {
                buf.extend_from_slice(&available[..take]);
            }
        }
        reader.consume(take);
        if complete {
            return Ok(if skipping { Line::TooLong } else { Line::Text(decode(&buf)) });
        }
    }
}

fn decode(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.trim_end_matches(['\n', '\r']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read_all(input: &[u8], limit: usize) -> Vec<Line> {
        let mut reader = tokio::io::BufReader::new(input);
        let mut lines = Vec::new();
        loop {
            let line = next_line(&mut reader, limit).await.expect("reading a slice cannot fail");
            let done = line == Line::End;
            lines.push(line);
            if done {
                return lines;
            }
        }
    }

    #[tokio::test]
    async fn splits_lines_and_keeps_a_last_line_without_newline() {
        let lines = read_all(b"one\r\ntwo\nthree", 64).await;
        assert_eq!(
            lines,
            vec![
                Line::Text("one".into()),
                Line::Text("two".into()),
                Line::Text("three".into()),
                Line::End,
            ]
        );
    }

    #[tokio::test]
    async fn skips_a_line_over_the_limit_and_reads_on() {
        let lines = read_all(b"0123456789abc\nok\n", 8).await;
        assert_eq!(lines, vec![Line::TooLong, Line::Text("ok".into()), Line::End]);
    }

    #[tokio::test]
    async fn invalid_utf8_is_replaced_not_rejected() {
        let lines = read_all(b"a\xffb\n", 64).await;
        assert_eq!(lines[0], Line::Text("a\u{fffd}b".into()));
    }
}
