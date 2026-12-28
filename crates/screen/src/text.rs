//! What the reader hands out: text without control characters, and cells with their style.

/// Longest decoded status field (title, message, app, id) in bytes.
pub const MAX_FIELD_BYTES: usize = 512;

/// Longest window title kept, in bytes; a longer title is cut at a character boundary.
pub const MAX_TITLE_BYTES: usize = 512;

/// A colour as the program set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// One screen cell: its text and style. A wide character is one cell with `wide` set, followed
/// by a cell with empty text that stands for its second column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellView {
    pub text: String,
    pub wide: bool,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

/// One row of cells. `wrapped` is set when the program's output continues on the next row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub cells: Vec<CellView>,
    pub wrapped: bool,
}

impl Line {
    /// The row's text with one space per blank column, so the width is kept.
    pub fn text(&self) -> String {
        self.cells.iter().map(|cell| cell.text.as_str()).collect()
    }
}

/// Removes control characters, which output may carry but text results must not.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// Cuts text to at most `max` bytes, at a character boundary.
pub fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Converts one row of a vt100 screen to cells. Blank cells keep their style (a background colour
/// on an erased line is still visible) and read as one space.
pub(crate) fn line(screen: &vt100::Screen, row: u16, cols: u16) -> Line {
    let cells = (0..cols).map(|col| cell_view(screen.cell(row, col))).collect();
    Line { cells, wrapped: screen.row_wrapped(row) }
}

fn cell_view(cell: Option<&vt100::Cell>) -> CellView {
    let Some(cell) = cell else {
        return blank();
    };
    let text = if cell.is_wide_continuation() {
        String::new()
    } else if cell.has_contents() {
        clean(cell.contents())
    } else {
        " ".into()
    };
    CellView {
        text,
        wide: cell.is_wide(),
        fg: color(cell.fgcolor()),
        bg: color(cell.bgcolor()),
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
        inverse: cell.inverse(),
    }
}

fn blank() -> CellView {
    CellView {
        text: " ".into(),
        wide: false,
        fg: Color::Default,
        bg: Color::Default,
        bold: false,
        dim: false,
        italic: false,
        underline: false,
        inverse: false,
    }
}

fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Default,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}
