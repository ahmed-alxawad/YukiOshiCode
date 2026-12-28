use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// One line read from an agent. Lines longer than the limit are dropped whole.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(String),
    TooLong,
}

/// Reads one line without letting it grow past `max` bytes. Returns `None` at the end of the
/// stream. A last line without a newline is still returned.
pub async fn read_line<R>(reader: &mut R, max: usize) -> std::io::Result<Option<Line>>
where
    R: AsyncBufRead + Unpin,
{
    let mut line = Vec::new();
    let mut too_long = false;
    let mut seen_any = false;
    loop {
        let (done, used) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                break;
            }
            seen_any = true;
            let (chunk, done) = match available.iter().position(|byte| *byte == b'\n') {
                Some(end) => (&available[..end], true),
                None => (available, false),
            };
            if !too_long {
                if line.len() + chunk.len() > max {
                    too_long = true;
                    line.clear();
                } else {
                    line.extend_from_slice(chunk);
                }
            }
            (done, if done { chunk.len() + 1 } else { chunk.len() })
        };
        reader.consume(used);
        if done {
            break;
        }
    }
    if !seen_any {
        return Ok(None);
    }
    if too_long {
        return Ok(Some(Line::TooLong));
    }
    let text = String::from_utf8_lossy(&line);
    Ok(Some(Line::Text(text.trim_end_matches('\r').to_string())))
}

#[cfg(test)]
mod tests {
    use tokio::io::BufReader;

    use super::*;

    async fn lines_of(input: &[u8], max: usize) -> Vec<Line> {
        let mut reader = BufReader::new(input);
        let mut out = Vec::new();
        while let Some(line) = read_line(&mut reader, max).await.expect("read") {
            out.push(line);
        }
        out
    }

    #[tokio::test]
    async fn splits_lines_and_keeps_a_last_line_without_newline() {
        let lines = lines_of(b"one\r\ntwo\nthree", 100).await;
        assert_eq!(
            lines,
            vec![Line::Text("one".into()), Line::Text("two".into()), Line::Text("three".into())]
        );
    }

    #[tokio::test]
    async fn drops_a_line_over_the_limit_and_reads_on() {
        let lines = lines_of(b"0123456789\nok\n", 4).await;
        assert_eq!(lines, vec![Line::TooLong, Line::Text("ok".into())]);
    }

    #[tokio::test]
    async fn empty_input_has_no_lines() {
        assert!(lines_of(b"", 4).await.is_empty());
    }
}
