//! Reading the lines that `codex app-server` prints: bounded length, invalid UTF-8 allowed.

use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

/// Longer lines are skipped with a notice. Generous, because one `item/completed` can hold a large
/// command output, but still a limit so that a broken server cannot exhaust memory.
pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Used when a line is too long: the rest of it is read and thrown away in pieces this big.
const SKIP_CHUNK: u64 = 8 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum LineRead {
    /// A line is in the buffer, without its line ending.
    Line,
    /// The line was longer than the limit. It has been read to its end and dropped.
    TooLong,
    /// The output has ended.
    Eof,
}

/// Reads one line into `buf`, never keeping more than `cap` bytes of it.
pub async fn read_capped_line<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    cap: usize,
) -> io::Result<LineRead>
where
    R: AsyncBufRead + Unpin,
{
    buf.clear();
    let read = (&mut *reader).take(cap as u64 + 1).read_until(b'\n', buf).await?;
    if read == 0 {
        return Ok(LineRead::Eof);
    }
    if buf.last() == Some(&b'\n') {
        strip_line_ending(buf);
        return Ok(LineRead::Line);
    }
    if buf.len() <= cap {
        // The output ended without a line ending: this is the last line.
        return Ok(LineRead::Line);
    }
    skip_to_line_end(reader).await?;
    buf.clear();
    Ok(LineRead::TooLong)
}

fn strip_line_ending(buf: &mut Vec<u8>) {
    buf.pop();
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

async fn skip_to_line_end<R>(reader: &mut R) -> io::Result<()>
where
    R: AsyncBufRead + Unpin,
{
    let mut scratch = Vec::new();
    loop {
        scratch.clear();
        let read = (&mut *reader).take(SKIP_CHUNK).read_until(b'\n', &mut scratch).await?;
        if read == 0 || scratch.last() == Some(&b'\n') {
            return Ok(());
        }
    }
}

/// Milliseconds since 1970, for the times the contract records.
pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// Keeps a text short enough for a notice or an error message, cut on a character boundary.
pub fn shorten(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    async fn lines_of(input: &[u8], cap: usize) -> Vec<(LineRead, String)> {
        let mut reader = BufReader::new(input);
        let mut buf = Vec::new();
        let mut out = Vec::new();
        loop {
            let kind = read_capped_line(&mut reader, &mut buf, cap).await.unwrap_or(LineRead::Eof);
            let text = String::from_utf8_lossy(&buf).into_owned();
            let done = kind == LineRead::Eof;
            out.push((kind, text));
            if done {
                return out;
            }
        }
    }

    #[tokio::test]
    async fn splits_lines_and_drops_line_endings() {
        let got = lines_of(b"one\r\ntwo\nthree", 64).await;
        let texts: Vec<&str> = got.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(texts, ["one", "two", "three", ""]);
        assert_eq!(got[3].0, LineRead::Eof);
    }

    #[tokio::test]
    async fn skips_a_line_longer_than_the_cap_and_reads_on() {
        let mut input = vec![b'x'; 40];
        input.extend_from_slice(b"\nok\n");
        let got = lines_of(&input, 10).await;
        assert_eq!(got[0].0, LineRead::TooLong);
        assert_eq!(got[1], (LineRead::Line, "ok".to_string()));
    }

    #[tokio::test]
    async fn keeps_invalid_utf8_as_text_without_failing() {
        let got = lines_of(b"a\xffb\n", 16).await;
        assert_eq!(got[0].0, LineRead::Line);
        assert!(got[0].1.starts_with('a') && got[0].1.ends_with('b'));
    }

    #[test]
    fn shorten_cuts_on_characters() {
        assert_eq!(shorten("abcdef", 3), "abc...");
        assert_eq!(shorten("ab", 3), "ab");
        assert_eq!(shorten("ééé", 2), "éé...");
    }
}
