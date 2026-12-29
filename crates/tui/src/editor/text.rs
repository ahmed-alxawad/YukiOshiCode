//! Grapheme and line helpers for the editor. Positions are byte offsets into the text and always
//! sit on a grapheme boundary, so slicing never splits a character.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::width;

/// Cells a tab takes. OpenTUI uses a fixed width rather than tab stops.
pub const TAB_WIDTH: usize = 2;

/// Cells for one grapheme as the editor draws it.
pub fn cells(grapheme: &str) -> usize {
    if grapheme == "\t" { TAB_WIDTH } else { width::grapheme_width(grapheme) }
}

/// Moves a position back to the boundary of the grapheme before it.
pub fn prev_boundary(text: &str, position: usize) -> usize {
    let position = clamp_to_char(text, position);
    if position == 0 {
        return 0;
    }
    let mut cursor = GraphemeCursor::new(position, text.len(), true);
    cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

/// Moves a position forward to the boundary of the grapheme after it.
pub fn next_boundary(text: &str, position: usize) -> usize {
    let position = clamp_to_char(text, position);
    if position >= text.len() {
        return text.len();
    }
    let mut cursor = GraphemeCursor::new(position, text.len(), true);
    cursor.next_boundary(text, 0).ok().flatten().unwrap_or(text.len())
}

/// Cells from the start of `text` to `byte`, one cell per line break, as the TypeScript prompt
/// measures offsets.
pub fn cells_before(text: &str, byte: usize) -> usize {
    let before = &text[..clamp_to_char(text, byte)];
    let lines = before.matches('\n').count();
    let cells: usize = before.graphemes(true).filter(|grapheme| *grapheme != "\n").map(cells).sum();
    lines + cells
}

/// Brings any offset to the nearest character boundary at or before it, within the text.
pub fn clamp_to_char(text: &str, position: usize) -> usize {
    let mut position = position.min(text.len());
    while position > 0 && !text.is_char_boundary(position) {
        position -= 1;
    }
    position
}

/// Start of the logical line (text between newlines) holding `position`.
pub fn line_start(text: &str, position: usize) -> usize {
    let position = clamp_to_char(text, position);
    text[..position].rfind('\n').map_or(0, |index| index + 1)
}

/// End of the logical line holding `position`, before its newline.
pub fn line_end(text: &str, position: usize) -> usize {
    let position = clamp_to_char(text, position);
    text[position..].find('\n').map_or(text.len(), |index| position + index)
}

/// The byte position `cells` cells into the text, counting one cell per line break.
pub fn byte_at_cells(text: &str, cells_in: usize) -> usize {
    let mut used = 0;
    for (offset, grapheme) in text.grapheme_indices(true) {
        let next = used + if grapheme == "\n" { 1 } else { cells(grapheme) };
        if next > cells_in {
            return offset;
        }
        used = next;
    }
    text.len()
}

/// The position on the row `start..end` whose column is `column` cells in. It stops before a
/// grapheme that would pass the column.
pub fn position_at_column(text: &str, start: usize, end: usize, column: usize) -> usize {
    let mut used = 0;
    let mut position = start;
    for (offset, grapheme) in text[start..end].grapheme_indices(true) {
        let next = used + cells(grapheme);
        if next > column {
            break;
        }
        used = next;
        position = start + offset + grapheme.len();
    }
    position
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_skip_whole_clusters() {
        let text = "e\u{301}😀";
        assert_eq!(next_boundary(text, 0), 3);
        assert_eq!(prev_boundary(text, text.len()), 3);
        assert_eq!(prev_boundary(text, 3), 0);
    }

    #[test]
    fn clamp_never_splits_a_character() {
        assert_eq!(clamp_to_char("你", 1), 0);
        assert_eq!(clamp_to_char("你", 9), 3);
    }
}
