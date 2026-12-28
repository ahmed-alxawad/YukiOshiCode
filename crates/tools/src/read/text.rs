//! Text pages: the lines one read returns, with the budgets, long lines, tails and byte order marks the
//! model sees. The file is streamed in chunks; a page reads only up to its last line, and a tail reads the
//! whole file once to count its lines.

use super::Page;
use super::index::{self, Record, SPACING, Stamp};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const MAX_READ_LINES: u64 = 2_000;
pub const MAX_READ_BYTES: usize = 50 * 1024;
/// The bytes read at a time. A page reads no further than its last line plus one chunk.
pub const CHUNK_BYTES: usize = 256 * 1024;
const TAIL_LINES: u64 = 100;
pub const EXCERPT_CHARS: usize = 2_000;
/// Enough UTF-8 bytes for the excerpt, including a byte order mark and a partial character at its end.
const EXCERPT_BYTES: usize = 4 * (EXCERPT_CHARS + 1);
const BOM: char = '\u{feff}';

/// A line with more bytes than a page holds. It is never returned whole: a page that starts on it carries
/// only its first characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Oversized {
    pub line: u64,
    pub bytes: u64,
    pub excerpt: String,
}

/// The lines of one page. `first_line` is the number of the first line, which differs from the offset
/// asked for when the offset is past the end or negative.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextPage {
    pub first_line: u64,
    pub lines: Vec<String>,
    pub next: Option<u64>,
    pub oversized: Option<Oversized>,
}

#[derive(Debug)]
pub enum PageError {
    Binary,
    Io(io::Error),
}

impl From<io::Error> for PageError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// One line of the file. `head` holds its first bytes, up to the number the caller asked to keep.
pub struct Line {
    pub start: u64,
    pub len: u64,
    pub terminated: bool,
    pub head: Vec<u8>,
}

/// Reads the lines of a file in order, from a recorded line start onwards, and notes the first NUL byte.
pub struct LineReader {
    file: File,
    path: PathBuf,
    size: u64,
    buf: Vec<u8>,
    pos: usize,
    buf_start: u64,
    record: Record,
    /// The byte from which the next line start is recorded.
    next_mark: u64,
}

impl LineReader {
    /// `initial` holds the first bytes of the file already read; the file is positioned after them.
    pub fn new(file: File, path: &Path, size: u64, stamp: Stamp, initial: Vec<u8>) -> Self {
        let record = index::lookup(path, size, stamp).unwrap_or_else(|| Record::new(size, stamp));
        let next_mark = record.marks.last().map_or(0, |mark| mark.1) + SPACING;
        Self {
            file,
            path: path.to_path_buf(),
            size,
            buf: initial,
            pos: 0,
            buf_start: 0,
            record,
            next_mark,
        }
    }

    /// Moves to the recorded line start nearest before `line`, and returns that start's line number.
    fn seek_before(&mut self, line: u64) -> io::Result<u64> {
        let (number, byte) = self.record.mark_before(line);
        self.file.seek(SeekFrom::Start(byte))?;
        self.buf.clear();
        self.pos = 0;
        self.buf_start = byte;
        Ok(number)
    }

    /// Notes a line start for later pages, once per `SPACING` bytes.
    fn note_line(&mut self, number: u64, start: u64) {
        if start >= self.next_mark {
            self.record.marks.push((number, start));
            self.next_mark = start + SPACING;
        }
    }

    /// Keeps what was learned about the file, so that the next page of it can start from the same place.
    fn save(&mut self) {
        self.record.scanned = self.record.scanned.max(self.buf_start + self.pos as u64);
        index::store(&self.path, self.record.clone());
    }

    fn refill(&mut self) -> io::Result<bool> {
        self.buf_start += self.buf.len() as u64;
        self.buf.clear();
        self.buf.resize(CHUNK_BYTES, 0);
        let filled = read_full(&mut self.file, &mut self.buf)?;
        self.buf.truncate(filled);
        self.pos = 0;
        Ok(filled > 0)
    }

    /// The next line without its line break, or `None` at the end. A last line without a break is returned
    /// too, and an empty one is not a line.
    pub fn next_line(&mut self, keep: usize) -> io::Result<Option<Line>> {
        if self.pos >= self.buf.len() && !self.refill()? {
            return Ok(None);
        }
        let start = self.buf_start + self.pos as u64;
        let mut line = Line { start, len: 0, terminated: false, head: Vec::new() };
        loop {
            let window = &self.buf[self.pos..];
            let (take, found) = match window.iter().position(|&byte| byte == b'\n') {
                Some(index) => (index, true),
                None => (window.len(), false),
            };
            let part = &window[..take];
            if self.record.first_nul.is_none()
                && let Some(index) = part.iter().position(|&byte| byte == 0)
            {
                self.record.first_nul = Some(self.buf_start + self.pos as u64 + index as u64);
            }
            if line.head.len() < keep {
                let room = keep - line.head.len();
                line.head.extend_from_slice(&part[..part.len().min(room)]);
            }
            line.len += take as u64;
            self.pos += take;
            if found {
                self.pos += 1;
                line.terminated = true;
                return Ok(Some(line));
            }
            if !self.refill()? {
                return Ok(Some(line));
            }
        }
    }
}

fn read_full(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// The rules for which lines a run keeps, shared by a page from the start and a tail.
struct Collector {
    /// A tail keeps the last lines of the file: it has no line budget, and an oversized line resets it.
    tail: bool,
    from: u64,
    limit: usize,
    file_size: u64,
    entries: Vec<String>,
    /// The bytes the entries take, each joined by one line break.
    size: u64,
    next: Option<u64>,
    /// Bytes up to the end of the last line taken; a NUL before this point makes the file binary.
    consumed: u64,
    oversized: Option<Oversized>,
}

#[derive(Debug, PartialEq, Eq)]
enum Run {
    Stopped,
    /// The file ended after this many lines.
    Finished(u64),
}

enum Flow {
    Continue,
    Stop,
}

impl Collector {
    fn new(from: u64, tail: bool, limit: usize, file_size: u64) -> Self {
        Self {
            tail,
            from,
            limit,
            file_size,
            entries: Vec::new(),
            size: 0,
            next: None,
            consumed: 0,
            oversized: None,
        }
    }

    fn accept(&mut self, number: u64, line: Line) -> Flow {
        if !self.tail && (self.entries.len() >= self.limit || self.size >= MAX_READ_BYTES as u64) {
            self.next = Some(number);
            return Flow::Stop;
        }
        let too_large = line.len > MAX_READ_BYTES as u64;
        if too_large && !self.tail && !self.entries.is_empty() {
            self.next = Some(number);
            return Flow::Stop;
        }
        let kept = if too_large { EXCERPT_BYTES.min(line.head.len()) } else { line.head.len() };
        let mut text = String::from_utf8_lossy(&line.head[..kept]).into_owned();
        // A byte order mark is content, except where the page starts at the top of the file, or at its
        // first line in a file too large for one chunk.
        if text.starts_with(BOM)
            && (line.start == 0
                || (!self.tail && number == self.from && self.file_size > CHUNK_BYTES as u64))
        {
            text.drain(..BOM.len_utf8());
        }
        let end = line.start + line.len + u64::from(line.terminated);
        if too_large {
            return self.take_oversized(number, &line, &text, end);
        }
        if text.ends_with('\r') {
            text.pop();
        }
        let cost = text.len() as u64 + u64::from(!self.entries.is_empty());
        if !self.tail && !self.entries.is_empty() && self.size + cost > MAX_READ_BYTES as u64 {
            self.next = Some(number);
            return Flow::Stop;
        }
        self.size += cost;
        self.entries.push(text);
        self.consumed = end;
        Flow::Continue
    }

    fn take_oversized(&mut self, number: u64, line: &Line, text: &str, end: u64) -> Flow {
        self.oversized = Some(Oversized {
            line: number,
            bytes: line.len,
            excerpt: head_units(text, EXCERPT_CHARS).to_owned(),
        });
        self.consumed = end;
        if !self.tail {
            if end < self.file_size {
                self.next = Some(number + 1);
            }
            return Flow::Stop;
        }
        self.entries.clear();
        self.size = 0;
        self.from = number + 1;
        Flow::Continue
    }

    /// Runs over the file's lines from `first`, the number of the line the reader is positioned at, keeping
    /// those the collector takes.
    fn run(mut self, reader: &mut LineReader, first: u64) -> io::Result<(Self, Run)> {
        let mut number = first - 1;
        loop {
            let keep = if number + 1 >= self.from { MAX_READ_BYTES } else { 0 };
            let Some(line) = reader.next_line(keep)? else {
                reader.record.total = Some(number);
                return Ok((self, Run::Finished(number)));
            };
            number += 1;
            reader.note_line(number, line.start);
            if number < self.from {
                continue;
            }
            if let Flow::Stop = self.accept(number, line) {
                return Ok((self, Run::Stopped));
            }
        }
    }

    /// Makes the page of a finished run. A tail keeps only the last lines that fit the byte budget.
    fn into_page(mut self, reader: &LineReader) -> Result<TextPage, PageError> {
        if self.tail {
            while self.size > MAX_READ_BYTES as u64 && self.entries.len() > 1 {
                let first = self.entries.remove(0);
                self.size -= first.len() as u64 + 1;
                self.from += 1;
            }
            self.consumed = self.file_size;
        }
        if reader.record.first_nul.is_some_and(|nul| nul < self.consumed) {
            return Err(PageError::Binary);
        }
        let oversized = self.oversized.take();
        let shown = if self.entries.is_empty() { oversized } else { None };
        let first_line = shown.as_ref().map_or(self.from, |item| item.line);
        Ok(TextPage { first_line, lines: self.entries, next: self.next, oversized: shown })
    }
}

/// The page of a file for the page the model asked for. The reader is saved for the next page of the file.
pub fn read_page(reader: &mut LineReader, page: Page) -> Result<TextPage, PageError> {
    let requested = match page.offset {
        None | Some(0) => 1,
        Some(offset) => offset,
    };
    let limit = page.limit.map_or(MAX_READ_LINES, |limit| limit.min(MAX_READ_LINES)) as usize;
    let result = if requested < 0 {
        let total = count_lines(reader)?;
        let from = (total as i64 + 1 + requested).max(1) as u64;
        forward(reader, from, limit)
    } else {
        forward_or_past_end(reader, page, requested as u64, limit)
    };
    reader.save();
    result
}

fn forward_or_past_end(
    reader: &mut LineReader,
    page: Page,
    requested: u64,
    limit: usize,
) -> Result<TextPage, PageError> {
    let first = reader.seek_before(requested)?;
    let (collector, run) =
        Collector::new(requested, false, limit, reader.size).run(reader, first)?;
    match run {
        Run::Finished(total) if total < requested => past_end(reader, page, total),
        _ => collector.into_page(reader),
    }
}

fn forward(reader: &mut LineReader, from: u64, limit: usize) -> Result<TextPage, PageError> {
    let first = reader.seek_before(from)?;
    let (collector, _) = Collector::new(from, false, limit, reader.size).run(reader, first)?;
    collector.into_page(reader)
}

/// The last lines of a file for an offset past its end.
fn past_end(reader: &mut LineReader, page: Page, total: u64) -> Result<TextPage, PageError> {
    let wanted = page.limit.map_or(TAIL_LINES, |limit| limit.min(TAIL_LINES)) as i64;
    let from = (total as i64 + 1 - wanted).max(1) as u64;
    let first = reader.seek_before(from)?;
    // A tail has no line budget, so the limit given to the collector is never read.
    let (collector, _) = Collector::new(from, true, 0, reader.size).run(reader, first)?;
    collector.into_page(reader)
}

/// Counts the lines of the whole file, from the last recorded line start when the count is not known yet.
fn count_lines(reader: &mut LineReader) -> Result<u64, PageError> {
    if let Some(total) = reader.record.total {
        return Ok(total);
    }
    let first = reader.seek_before(u64::MAX)?;
    let (_, run) = Collector::new(u64::MAX, false, 0, reader.size).run(reader, first)?;
    match run {
        Run::Finished(total) => Ok(total),
        Run::Stopped => Ok(0),
    }
}

/// The whole of a small file, when it is short enough to be shown without a page. `None` means it needs
/// the paged reading.
pub fn whole_file(bytes: &[u8]) -> Option<TextPage> {
    let decoded = String::from_utf8_lossy(bytes);
    let text = decoded.strip_prefix(BOM).unwrap_or(decoded.as_ref());
    let pieces: Vec<&str> = text.split('\n').collect();
    let count = if pieces.last() == Some(&"") { pieces.len() - 1 } else { pieces.len() };
    if count as u64 > MAX_READ_LINES || text.len() > MAX_READ_BYTES {
        return None;
    }
    let lines = pieces.into_iter().take(count).map(str::to_owned).collect();
    Some(TextPage { first_line: 1, lines, next: None, oversized: None })
}

/// The longest prefix of `text` with at most `limit` UTF-16 code units, never cut inside a character.
fn head_units(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        let width = character.len_utf16();
        if units + width > limit {
            return &text[..index];
        }
        units += width;
    }
    text
}
