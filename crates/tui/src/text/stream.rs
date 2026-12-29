//! Markdown that arrives in pieces.
//!
//! The text is cut into blocks at blank lines that are followed by a line
//! starting a new block: a line that is not indented and is not a list item,
//! outside a code fence. Each cut is decided from the lines already received,
//! so a finished block is rendered once and kept. Only the unfinished tail is
//! parsed again when it changes, and only when lines are asked for.

use std::ops::Range;

use ratatui::text::Line;

use crate::text::markdown::{self, MarkdownPalette};

/// Finds the end of each finished block. The scanner remembers where it
/// stopped, so every line is read once.
#[derive(Debug, Default, Clone)]
pub(crate) struct Scanner {
    /// Start of the next line to read.
    pos: usize,
    /// Start of the block that is being collected.
    block_start: usize,
    /// Start of the blank lines that may end the block, if any were read.
    blank_start: Option<usize>,
    /// The fence character while inside a fenced code block.
    fence: Option<char>,
}

impl Scanner {
    /// The next finished block of `text`, if the lines read so far end one.
    /// With `last` set, the text is complete and the final block is returned
    /// as well, when it is not empty.
    pub(crate) fn next_block(&mut self, text: &str, last: bool) -> Option<Range<usize>> {
        loop {
            let rest = &text[self.pos..];
            let line_end = match rest.find('\n') {
                Some(newline) => self.pos + newline + 1,
                None if last && !rest.is_empty() => text.len(),
                None => return None,
            };
            let line_start = self.pos;
            self.pos = line_end;
            let line = text[line_start..line_end].trim_end_matches(['\n', '\r']);
            if let Some(fence) = self.fence {
                if is_fence_close(line, fence) {
                    self.fence = None;
                }
                continue;
            }
            if line.trim().is_empty() {
                self.blank_start.get_or_insert(line_start);
                continue;
            }
            if let Some(blank) = self
                .blank_start
                .take()
                .filter(|&blank| blank > self.block_start && starts_block(line))
            {
                let block = self.block_start..blank;
                self.block_start = line_start;
                self.fence = fence_open(line);
                return Some(block);
            }
            self.fence = self.fence.or_else(|| fence_open(line));
        }
    }

    /// Moves every position back by `offset` bytes, after the text before it was removed.
    pub(crate) fn shift(&mut self, offset: usize) {
        self.pos -= offset;
        self.block_start -= offset;
        self.blank_start = self.blank_start.map(|start| start - offset);
    }

    pub(crate) fn block_start(&self) -> usize {
        self.block_start
    }
}

/// A line may start a new block only when it is not indented and is not a list item.
fn starts_block(line: &str) -> bool {
    let first = line.chars().next();
    if matches!(first, Some(' ' | '\t')) {
        return false;
    }
    !is_list_item(line)
}

fn is_list_item(line: &str) -> bool {
    let mut chars = line.chars();
    match chars.next() {
        Some('-' | '*' | '+') => matches!(chars.next(), Some(' ' | '\t')),
        Some(digit) if digit.is_ascii_digit() => {
            let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
            rest.starts_with(". ") || rest.starts_with(") ")
        }
        _ => false,
    }
}

/// The fence character when `line` opens a fenced code block.
fn fence_open(line: &str) -> Option<char> {
    let trimmed = line.trim_start();
    let marker = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let run = trimmed.chars().take_while(|c| *c == marker).count();
    (run >= 3).then_some(marker)
}

/// A closing fence is a run of at least three of the opening character, and nothing else.
fn is_fence_close(line: &str, fence: char) -> bool {
    let trimmed = line.trim();
    let run = trimmed.chars().take_while(|c| *c == fence).count();
    run >= 3 && run == trimmed.chars().count()
}

/// Renders markdown that is complete. Equal to feeding the same text to
/// [`MarkdownStream`] in any number of pieces.
pub fn render_document(text: &str, width: usize, palette: &MarkdownPalette) -> Vec<Line<'static>> {
    let mut scanner = Scanner::default();
    let mut lines = Vec::new();
    while let Some(block) = scanner.next_block(text, true) {
        push_block(&mut lines, &text[block], width, palette);
    }
    push_block(&mut lines, &text[scanner.block_start()..], width, palette);
    lines
}

fn push_block(lines: &mut Vec<Line<'static>>, text: &str, width: usize, palette: &MarkdownPalette) {
    if text.trim().is_empty() {
        return;
    }
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.extend(markdown::render(text, width, palette));
}

/// Markdown received in pieces. Finished blocks are kept as lines; the
/// unfinished tail is parsed again when its lines are asked for after a change.
#[derive(Debug, Clone)]
pub struct MarkdownStream {
    width: usize,
    palette: MarkdownPalette,
    tail: String,
    scanner: Scanner,
    finished: Vec<Line<'static>>,
    tail_lines: Vec<Line<'static>>,
    tail_is_stale: bool,
    parsed_bytes: usize,
}

impl MarkdownStream {
    pub fn new(width: usize, palette: MarkdownPalette) -> Self {
        Self {
            width: width.max(1),
            palette,
            tail: String::new(),
            scanner: Scanner::default(),
            finished: Vec::new(),
            tail_lines: Vec::new(),
            tail_is_stale: false,
            parsed_bytes: 0,
        }
    }

    /// Appends the next piece of text. Blocks that the piece finishes are rendered now.
    pub fn push(&mut self, piece: &str) {
        if piece.is_empty() {
            return;
        }
        self.tail.push_str(piece);
        self.tail_is_stale = true;
        self.close_blocks(false);
    }

    /// Marks the text as complete: the last line and the tail become a block.
    pub fn finish(&mut self) {
        self.close_blocks(true);
        self.tail_is_stale = true;
    }

    /// Lines of the finished blocks. They do not change until more text completes a block.
    pub fn finished_lines(&self) -> &[Line<'static>] {
        &self.finished
    }

    /// Lines of the unfinished tail. Parsed again only if text was pushed since the last call.
    pub fn tail_lines(&mut self) -> &[Line<'static>] {
        if self.tail_is_stale {
            self.tail_lines.clear();
            self.parsed_bytes += self.tail.len();
            if !self.tail.trim().is_empty() {
                self.tail_lines = markdown::render(&self.tail, self.width, &self.palette);
            }
            self.tail_is_stale = false;
        }
        &self.tail_lines
    }

    /// Every line of the document so far, finished blocks first.
    pub fn lines(&mut self) -> Vec<Line<'static>> {
        let mut lines = self.finished.clone();
        let tail = self.tail_lines().to_vec();
        if !lines.is_empty() && !tail.is_empty() {
            lines.push(Line::default());
        }
        lines.extend(tail);
        lines
    }

    /// Bytes handed to the markdown parser so far. Finished blocks count once.
    pub fn parsed_bytes(&self) -> usize {
        self.parsed_bytes
    }

    fn close_blocks(&mut self, last: bool) {
        let mut finished_ranges = Vec::new();
        while let Some(block) = self.scanner.next_block(&self.tail, last) {
            finished_ranges.push(block);
        }
        if finished_ranges.is_empty() {
            return;
        }
        for block in finished_ranges {
            let text = &self.tail[block];
            if text.trim().is_empty() {
                continue;
            }
            self.parsed_bytes += text.len();
            if !self.finished.is_empty() {
                self.finished.push(Line::default());
            }
            self.finished.extend(markdown::render(text, self.width, &self.palette));
        }
        let consumed = self.scanner.block_start();
        self.tail.drain(..consumed);
        self.scanner.shift(consumed);
    }
}
