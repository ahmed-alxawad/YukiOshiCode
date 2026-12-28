//! Reading the lines that `codex app-server` prints: bounded length, invalid UTF-8 allowed.

use std::{io, path::Path};

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};
use yukioshi_agent_jobtools::redact::redact;
use yukioshi_agent_protocol::SessionSummary;

/// Longest title of a listed session, in characters.
const TITLE_CHARS: usize = 80;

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

/// Reads a `thread/list` answer. Only threads whose working folder is `folder` and that are not
/// subagents are kept: the folder is checked here too, not only by the request.
pub fn sessions_from_list(result: &Value, folder: &Path) -> Vec<SessionSummary> {
    let threads = result.get("data").and_then(Value::as_array).map(Vec::as_slice);
    threads
        .unwrap_or_default()
        .iter()
        .filter(|thread| thread.get("parentThreadId").is_none_or(Value::is_null))
        .filter(|thread| thread.get("cwd").and_then(Value::as_str).map(Path::new) == Some(folder))
        .filter_map(|thread| {
            let id = thread.get("id")?.as_str()?.to_string();
            let title = thread
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| thread.get("preview").and_then(Value::as_str))
                .filter(|text| !text.is_empty())
                .map(|text| shorten(text, TITLE_CHARS));
            // Codex counts seconds; the backend counts milliseconds.
            let updated =
                thread.get("updatedAt").and_then(Value::as_u64).map(|s| s.saturating_mul(1000));
            Some(SessionSummary { id, title, updated, possibly_in_use: false })
        })
        .collect()
}

/// Keeps a text short enough for a notice or an error message, cut on a character boundary.
pub fn shorten(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_string(),
    }
}

/// Text for an event or an error: secrets are masked first, then it is cut.
pub fn preview(text: &str, max_chars: usize) -> String {
    shorten(&redact(text), max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::BufReader;

    #[test]
    fn a_thread_list_keeps_only_this_folders_top_threads_with_their_title_and_time() {
        let folder = Path::new("/work/a");
        let result = json!({"data": [
            {"id": "t1", "cwd": "/work/a", "name": "named", "preview": "p", "updatedAt": 7,
             "parentThreadId": null},
            {"id": "t2", "cwd": "/work/a", "name": null, "preview": "from preview",
             "updatedAt": 8, "parentThreadId": null},
            {"id": "sub", "cwd": "/work/a", "preview": "subagent", "parentThreadId": "t1"},
            {"id": "other", "cwd": "/work/b", "preview": "elsewhere", "parentThreadId": null},
        ]});
        let found = sessions_from_list(&result, folder);
        assert_eq!(
            found,
            vec![
                SessionSummary {
                    id: "t1".into(),
                    title: Some("named".into()),
                    updated: Some(7000),
                    possibly_in_use: false
                },
                SessionSummary {
                    id: "t2".into(),
                    title: Some("from preview".into()),
                    updated: Some(8000),
                    possibly_in_use: false
                },
            ]
        );
    }

    #[test]
    fn an_answer_without_data_lists_nothing() {
        assert!(sessions_from_list(&json!({}), Path::new("/work/a")).is_empty());
    }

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
    fn preview_masks_a_secret_before_it_is_cut() {
        assert_eq!(preview("token sk-abcdefghijk123 end", 20), "token [redacted] end");
        assert_eq!(preview("token sk-abcdefghijk123 end", 9), "token [re...");
    }

    #[test]
    fn shorten_cuts_on_characters() {
        assert_eq!(shorten("abcdef", 3), "abc...");
        assert_eq!(shorten("ab", 3), "ab");
        assert_eq!(shorten("ééé", 2), "éé...");
    }
}
