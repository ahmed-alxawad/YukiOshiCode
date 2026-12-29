//! Soft-wrapped rows of the editor, as OpenTUI lays them out: by character, or by word as
//! the prompt does. Rows are byte ranges, widths are cells.

use unicode_segmentation::UnicodeSegmentation;

use super::text::{self, cells};
use super::words::{BreakKind, break_after, is_closing_punctuation};

/// How long lines are broken. The prompt wraps by word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WrapMode {
    #[default]
    Word,
    Char,
}

/// One row on screen. A space that was dropped at a wrap sits between `end` and the next
/// row's `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub start: usize,
    pub end: usize,
    pub width: usize,
    /// Whether the next row continues the same logical line.
    pub continues: bool,
}

/// Every row of `text`. Without a wrap width a row is a logical line.
pub(super) fn rows(text: &str, wrap: Option<usize>, mode: WrapMode) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut line_start = 0;
    loop {
        let line_end = text::line_end(text, line_start);
        let mut builder = Builder::new(line_start, wrap.map_or(usize::MAX, |width| width.max(1)));
        match mode {
            WrapMode::Char => builder.split(text, line_start, line_end),
            WrapMode::Word => builder.words(text, line_start, line_end),
        }
        builder.finish();
        rows.append(&mut builder.rows);
        if line_end >= text.len() {
            return rows;
        }
        line_start = line_end + 1;
    }
}

struct Builder {
    rows: Vec<Row>,
    start: usize,
    end: usize,
    used: usize,
    limit: usize,
}

impl Builder {
    fn new(start: usize, limit: usize) -> Self {
        Self { rows: Vec::new(), start, end: start, used: 0, limit }
    }

    fn commit(&mut self, continues: bool) {
        self.rows.push(Row { start: self.start, end: self.end, width: self.used, continues });
        self.start = self.end;
        self.used = 0;
    }

    /// Ends the line. Spaces dropped at its very end leave no row of their own.
    fn finish(&mut self) {
        match self.rows.last_mut() {
            Some(last) if self.start == self.end && self.used == 0 => last.continues = false,
            _ => self.commit(false),
        }
    }

    fn add(&mut self, end: usize, width: usize) {
        self.end = end;
        self.used += width;
    }

    /// Fills rows grapheme by grapheme. A grapheme wider than a row gets a row to itself.
    fn split(&mut self, text: &str, from: usize, to: usize) {
        for (offset, grapheme) in text[from..to].grapheme_indices(true) {
            let size = cells(grapheme);
            if self.used > 0 && self.used + size > self.limit {
                self.commit(true);
            }
            self.add(from + offset + grapheme.len(), size);
        }
    }

    /// Places a piece that must not be cut unless it is wider than a whole row.
    fn piece(&mut self, text: &str, from: usize, to: usize) {
        let width: usize = text[from..to].graphemes(true).map(cells).sum();
        if self.used > 0 && self.used + width > self.limit {
            self.commit(true);
        }
        if width > self.limit {
            self.split(text, from, to);
        } else {
            self.add(to, width);
        }
    }

    /// Fills rows word by word. A space that does not fit is dropped, unless it is part of
    /// the indentation of the line.
    fn words(&mut self, text: &str, line_start: usize, line_end: usize) {
        let mut piece_start = line_start;
        let mut has_content = false;
        let line = &text[line_start..line_end];
        for (offset, grapheme) in line.grapheme_indices(true) {
            let at = line_start + offset;
            let after = at + grapheme.len();
            let kind = break_after(grapheme, &text[after..line_end]);
            match kind {
                BreakKind::None => continue,
                BreakKind::Punctuation if is_closing_punctuation(&text[after..line_end]) => {
                    continue;
                }
                BreakKind::Whitespace => {
                    if at > piece_start {
                        self.piece(text, piece_start, at);
                        has_content = true;
                    }
                    self.space(text, at, after, has_content);
                }
                _ => {
                    self.piece(text, piece_start, after);
                    has_content = true;
                }
            }
            piece_start = after;
        }
        if piece_start < line_end {
            self.piece(text, piece_start, line_end);
        }
    }

    fn space(&mut self, text: &str, from: usize, to: usize, has_content: bool) {
        let width: usize = text[from..to].graphemes(true).map(cells).sum();
        if has_content && (self.used + width > self.limit || self.used == 0) {
            if self.used > 0 {
                self.commit(true);
            }
            self.start = to;
            self.end = to;
            return;
        }
        self.piece(text, from, to);
    }
}

/// The row that holds `position`: the last row of its line that starts at or before it.
pub(super) fn row_of(rows: &[Row], position: usize) -> usize {
    rows.partition_point(|row| row.start <= position).saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str, width: usize, mode: WrapMode) -> Vec<&str> {
        rows(text, Some(width), mode).iter().map(|row| &text[row.start..row.end]).collect()
    }

    #[test]
    fn character_wrap_fills_every_row() {
        assert_eq!(texts("abcdefg", 3, WrapMode::Char), ["abc", "def", "g"]);
    }

    #[test]
    fn word_wrap_keeps_words_and_drops_the_space_that_does_not_fit() {
        assert_eq!(texts("abc def", 3, WrapMode::Word), ["abc", "def"]);
        assert_eq!(texts("ab cdefgh", 4, WrapMode::Word), ["ab ", "cdef", "gh"]);
    }
}
