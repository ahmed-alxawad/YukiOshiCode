//! Event logs: one JSON event per line, always appended at the end. A line counts once its newline
//! is written. A last line without one is a torn write: readers drop it and appends cut it off.
//! Event numbers rise along the file, which lets reads jump to the right place by bisection.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};

use serde::Deserialize;
use tracing::warn;
use yukioshi_agent_protocol::Event;

use crate::sys;

/// The first piece read from the end when looking for the last event. Doubled until one is found.
const TAIL_WINDOW: u64 = 64 * 1024;
const BACKWARD_CHUNK: usize = 4 * 1024;

#[derive(Deserialize)]
struct SeqOnly {
    seq: u64,
}

struct Probe {
    start: u64,
    seq: u64,
}

fn seq_of(line: &[u8]) -> Option<u64> {
    serde_json::from_slice::<SeqOnly>(line).ok().map(|only| only.seq)
}

/// Events of the log at `path` with a number above `after`, oldest first, at most `limit`.
/// A log that does not exist yet has no events.
pub fn read_events_at(path: &Path, after: u64, limit: usize) -> io::Result<Vec<Event>> {
    let Some(mut file) = open_if_exists(path)? else {
        return Ok(Vec::new());
    };
    read_after(&mut file, path, after, limit)
}

/// Number of the last complete event at `path`, or None when there is none.
pub fn tail_seq_at(path: &Path) -> io::Result<Option<u64>> {
    match open_if_exists(path)? {
        Some(mut file) => tail_seq(&mut file),
        None => Ok(None),
    }
}

fn open_if_exists(path: &Path) -> io::Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn read_after<R: Read + Seek>(
    reader: &mut R,
    path: &Path,
    after: u64,
    limit: usize,
) -> io::Result<Vec<Event>> {
    let len = reader.seek(SeekFrom::End(0))?;
    let low = first_line_after(reader, len, after)?;
    let Some(first) = first_line_from(reader, low, len)? else {
        return Ok(Vec::new());
    };
    reader.seek(SeekFrom::Start(first.start))?;
    let mut lines = BufReader::new(reader);
    let mut events = Vec::new();
    let mut line = Vec::new();
    while events.len() < limit {
        line.clear();
        if lines.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.last() != Some(&b'\n') {
            warn!(path = %path.display(), "dropped a half-written last line of an event log");
            break;
        }
        match serde_json::from_slice::<Event>(&line) {
            Ok(event) if event.seq > after => events.push(event),
            Ok(_) => {}
            Err(_) if line.iter().all(u8::is_ascii_whitespace) => {}
            Err(err) => {
                warn!(path = %path.display(), error = %err, "skipped a damaged event line");
            }
        }
    }
    Ok(events)
}

/// Smallest position from which the first complete line has a number above `after`. Bisection
/// over positions: the test "the next line is above `after`" only gets truer as the position grows.
/// Past the last complete line the test counts as true, so a torn tail does not break the order.
fn first_line_after<R: Read + Seek>(reader: &mut R, len: u64, after: u64) -> io::Result<u64> {
    let (mut low, mut high) = (0, len);
    while low < high {
        let middle = low + (high - low) / 2;
        let above = match first_line_from(reader, middle, len)? {
            Some(probe) => probe.seq > after,
            None => true,
        };
        if above {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    Ok(low)
}

/// The first complete line that starts at or after `position`, with its event number. Lines that
/// do not parse are passed over quietly, because probing runs many times per read.
fn first_line_from<R: Read + Seek>(
    reader: &mut R,
    position: u64,
    len: u64,
) -> io::Result<Option<Probe>> {
    if position >= len {
        return Ok(None);
    }
    let mut lines = BufReader::new(reader);
    lines.seek(SeekFrom::Start(position.saturating_sub(1)))?;
    let mut at = position;
    if position > 0 {
        // The byte before the position tells whether the position is already a line start.
        let mut skipped = Vec::new();
        at = position - 1 + lines.read_until(b'\n', &mut skipped)? as u64;
    }
    let mut line = Vec::new();
    while at < len {
        line.clear();
        let read = lines.read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        let start = at;
        at += read as u64;
        if line.last() != Some(&b'\n') {
            break;
        }
        if let Some(seq) = seq_of(&line) {
            return Ok(Some(Probe { start, seq }));
        }
    }
    Ok(None)
}

pub fn tail_seq<R: Read + Seek>(reader: &mut R) -> io::Result<Option<u64>> {
    let len = reader.seek(SeekFrom::End(0))?;
    let mut window = TAIL_WINDOW;
    loop {
        let size = window.min(len);
        reader.seek(SeekFrom::Start(len - size))?;
        let mut bytes = vec![0u8; usize::try_from(size).map_err(io::Error::other)?];
        reader.read_exact(&mut bytes)?;
        // The piece after the last newline is a torn line or empty, so it is not looked at.
        let found = bytes.rsplit(|&byte| byte == b'\n').skip(1).find_map(seq_of);
        if found.is_some() || size == len {
            return Ok(found);
        }
        window = window.saturating_mul(2);
    }
}

/// Where a log that keeps only its last `keep` bytes can start: after the first newline from that
/// point, so that no line is cut. None when nothing can be dropped, or when only the last event
/// would be dropped.
pub fn front_cut<R: Read + Seek>(reader: &mut R, len: u64, keep: u64) -> io::Result<Option<u64>> {
    if keep >= len {
        return Ok(None);
    }
    let start = len - keep;
    let mut lines = BufReader::new(reader);
    lines.seek(SeekFrom::Start(start))?;
    let mut partial = Vec::new();
    let cut = start + lines.read_until(b'\n', &mut partial)? as u64;
    if partial.last() != Some(&b'\n') || cut >= len {
        return Ok(None);
    }
    Ok(Some(cut))
}

pub fn copy_from<R: Read + Seek, W: Write>(
    reader: &mut R,
    offset: u64,
    writer: &mut W,
) -> io::Result<()> {
    reader.seek(SeekFrom::Start(offset))?;
    io::copy(reader, writer)?;
    Ok(())
}

/// Appends one line, which must end with a newline. A torn line from an earlier crash is cut off
/// first, so that the new line starts on its own. A failed write is rolled back.
pub fn append_line(path: &Path, line: &[u8]) -> io::Result<()> {
    let mut file = sys::private_options().read(true).append(true).create(true).open(path)?;
    let mut len = file.seek(SeekFrom::End(0))?;
    if len > 0 && last_byte(&mut file, len)? != b'\n' {
        let whole = end_of_last_line(&mut file, len)?;
        warn!(path = %path.display(), "dropped a half-written last line before appending");
        file.set_len(whole)?;
        len = whole;
    }
    if let Err(err) = file.write_all(line) {
        return Err(rollback(&file, len, err));
    }
    Ok(())
}

fn last_byte<R: Read + Seek>(reader: &mut R, len: u64) -> io::Result<u8> {
    reader.seek(SeekFrom::Start(len - 1))?;
    let mut byte = [0u8; 1];
    reader.read_exact(&mut byte)?;
    Ok(byte[0])
}

/// Offset just after the last newline, or 0 when there is none.
fn end_of_last_line<R: Read + Seek>(reader: &mut R, len: u64) -> io::Result<u64> {
    let mut chunk = vec![0u8; BACKWARD_CHUNK];
    let mut end = len;
    while end > 0 {
        let start = end.saturating_sub(BACKWARD_CHUNK as u64);
        let size = usize::try_from(end - start).map_err(io::Error::other)?;
        reader.seek(SeekFrom::Start(start))?;
        reader.read_exact(&mut chunk[..size])?;
        if let Some(index) = chunk[..size].iter().rposition(|&byte| byte == b'\n') {
            return Ok(start + index as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

fn rollback(file: &File, len: u64, err: io::Error) -> io::Error {
    match file.set_len(len) {
        Ok(()) => err,
        Err(cut) => io::Error::new(
            err.kind(),
            format!(
                "{err}; the partial line could not be removed ({cut}); the next append drops it"
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Cursor, path::PathBuf};

    use super::*;

    fn line(seq: u64, padding: usize) -> Vec<u8> {
        let text = "x".repeat(padding);
        format!(
            "{{\"seq\":{seq},\"job\":\"j\",\"time\":0,\"type\":\"text\",\"delta\":\"{text}\"}}\n"
        )
        .into_bytes()
    }

    fn log_of(seqs: &[u64], padding: usize) -> Vec<u8> {
        seqs.iter().flat_map(|&seq| line(seq, padding)).collect()
    }

    fn path() -> PathBuf {
        PathBuf::from("events.jsonl")
    }

    fn seqs(events: &[Event]) -> Vec<u64> {
        events.iter().map(|event| event.seq).collect()
    }

    /// Counts the bytes that the reader hands out, so that a test can show what a read touches.
    struct Counting<R> {
        inner: R,
        read: u64,
    }

    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let count = self.inner.read(buf)?;
            self.read += count as u64;
            Ok(count)
        }
    }

    impl<R: Seek> Seek for Counting<R> {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.inner.seek(position)
        }
    }

    #[test]
    fn reads_after_a_number_match_a_plain_scan_for_every_position() {
        let numbers: Vec<u64> = (1..=300).map(|n| n * 3).collect();
        let bytes = log_of(&numbers, 20);
        for after in 0..=910 {
            let mut cursor = Cursor::new(bytes.clone());
            let got = read_after(&mut cursor, &path(), after, usize::MAX).expect("read");
            let want: Vec<u64> = numbers.iter().copied().filter(|&seq| seq > after).collect();
            assert_eq!(seqs(&got), want, "after {after}");
        }
    }

    #[test]
    fn limit_caps_the_events_returned() {
        let bytes = log_of(&[1, 2, 3, 4, 5], 4);
        let got = read_after(&mut Cursor::new(bytes), &path(), 1, 2).expect("read");
        assert_eq!(seqs(&got), vec![2, 3]);
    }

    #[test]
    fn a_read_after_the_end_touches_only_a_few_kilobytes_of_a_50_mb_log() {
        let line_count = 500_000_u64;
        let bytes = log_of(&(1..=line_count).collect::<Vec<_>>(), 60);
        assert!(bytes.len() > 50 * 1024 * 1024 - 10_000_000, "log is {} bytes", bytes.len());
        let mut counting = Counting { inner: Cursor::new(bytes), read: 0 };

        let got = read_after(&mut counting, &path(), line_count - 3, 10).expect("read");

        assert_eq!(seqs(&got), vec![line_count - 2, line_count - 1, line_count]);
        assert!(counting.read < 1024 * 1024, "read {} bytes", counting.read);
    }

    #[test]
    fn a_half_written_last_line_is_dropped() {
        let mut bytes = log_of(&[1, 2], 4);
        bytes.extend_from_slice(b"{\"seq\":3,\"job\":\"j\",\"ti");
        let got = read_after(&mut Cursor::new(bytes), &path(), 0, 10).expect("read");
        assert_eq!(seqs(&got), vec![1, 2]);
    }

    #[test]
    fn a_damaged_line_in_the_middle_is_skipped() {
        let mut bytes = log_of(&[1], 4);
        bytes.extend_from_slice(b"garbage line\n");
        bytes.extend(log_of(&[3], 4));
        let got = read_after(&mut Cursor::new(bytes), &path(), 0, 10).expect("read");
        assert_eq!(seqs(&got), vec![1, 3]);
    }

    #[test]
    fn tail_seq_finds_the_last_complete_event_past_a_torn_line() {
        let mut bytes = log_of(&[4, 5], 4);
        bytes.extend_from_slice(b"{\"seq\":6,\"jo");
        assert_eq!(tail_seq(&mut Cursor::new(bytes)).expect("tail"), Some(5));
    }

    #[test]
    fn tail_seq_reads_past_a_line_longer_than_the_first_window() {
        let mut bytes = log_of(&[7], 200 * 1024);
        bytes.extend(log_of(&[8], 4));
        assert_eq!(tail_seq(&mut Cursor::new(bytes)).expect("tail"), Some(8));
    }

    #[test]
    fn tail_seq_of_an_empty_log_is_none() {
        assert_eq!(tail_seq(&mut Cursor::new(Vec::new())).expect("tail"), None);
    }

    #[test]
    fn front_cut_starts_at_a_line_and_keeps_the_last_event() {
        let bytes = log_of(&[1, 2, 3, 4, 5, 6], 10);
        let len = bytes.len() as u64;
        let cut = front_cut(&mut Cursor::new(bytes.clone()), len, len / 2)
            .expect("cut")
            .expect("some cut");
        // The cut lands on the start of line 4, which the cut drops, so the kept part is smaller
        // than the target. That is on purpose: a cut never splits a line.
        let kept = bytes[cut as usize..].to_vec();
        assert!(kept.len() as u64 <= len / 2);
        assert_eq!(
            seqs(&read_after(&mut Cursor::new(kept), &path(), 0, 10).expect("read")),
            vec![5, 6]
        );
    }

    #[test]
    fn front_cut_refuses_to_drop_the_last_event() {
        let bytes = log_of(&[1], 300);
        let len = bytes.len() as u64;
        assert_eq!(front_cut(&mut Cursor::new(bytes), len, 10).expect("cut"), None);
    }

    #[test]
    fn append_cuts_off_a_torn_line_first() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("events.jsonl");
        let mut bytes = log_of(&[1, 2], 4);
        bytes.extend_from_slice(b"{\"seq\":3,\"jo");
        fs::write(&file, &bytes).expect("torn log");

        append_line(&file, &line(3, 4)).expect("append");

        let got = read_events_at(&file, 0, 10).expect("read");
        assert_eq!(seqs(&got), vec![1, 2, 3]);
    }
}
