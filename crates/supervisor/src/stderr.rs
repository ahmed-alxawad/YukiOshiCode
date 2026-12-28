//! Reads a child's stderr for as long as the pipe is open, keeping only its last bytes.
//! Reading never stops early: a child that writes into a full pipe would block.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::task::JoinHandle;

/// The most stderr kept for error messages.
const TAIL_BYTES: usize = 64 << 10;
const READ_CHUNK: usize = 8 << 10;

#[derive(Default)]
pub(crate) struct StderrTail {
    bytes: VecDeque<u8>,
}

impl StderrTail {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        let kept = &chunk[chunk.len().saturating_sub(TAIL_BYTES)..];
        let overflow = (self.bytes.len() + kept.len()).saturating_sub(TAIL_BYTES);
        self.bytes.drain(..overflow);
        self.bytes.extend(kept);
    }

    pub(crate) fn text(&self) -> String {
        let bytes: Vec<u8> = self.bytes.iter().copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Reads `pipe` to its end in a task. The task ends when the pipe does, or when
/// reading fails, which only happens once the child's pipe is gone.
pub(crate) fn read_into<R>(mut pipe: R, tail: Arc<Mutex<StderrTail>>) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buf = vec![0u8; READ_CHUNK];
        loop {
            match pipe.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => tail.lock().unwrap_or_else(PoisonError::into_inner).push(&buf[..n]),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_last_64_kb_across_chunks() {
        let mut tail = StderrTail::default();
        tail.push(b"head-");
        tail.push(&vec![b'x'; TAIL_BYTES]);
        tail.push(b"the-end");
        let text = tail.text();
        assert_eq!(text.len(), TAIL_BYTES);
        assert!(text.ends_with("the-end"));
    }

    #[test]
    fn a_chunk_bigger_than_the_limit_keeps_its_last_part() {
        let mut tail = StderrTail::default();
        let mut chunk = vec![b'a'; TAIL_BYTES + 10];
        chunk[TAIL_BYTES + 9] = b'z';
        tail.push(&chunk);
        assert_eq!(tail.text().len(), TAIL_BYTES);
        assert!(tail.text().ends_with('z'));
    }
}
