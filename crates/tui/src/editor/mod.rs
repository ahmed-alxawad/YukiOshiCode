//! The prompt editor: text, cursor, selection, undo and pasted summaries.
//!
//! Port of the textarea that the TypeScript prompt uses (OpenTUI's TextareaRenderable and
//! EditBuffer, @opentui/core 0.9.18). Commands are the `input.*` and `prompt.history.*` names
//! from the key table, so the key layer only maps keys to names. Typed characters and pasted
//! text are separate methods, as they are in the TypeScript prompt.
//!
//! Positions are byte offsets that always sit on a grapheme boundary.

mod attachment;
mod command;
mod compose;
mod document;
mod history;
mod layout;
mod marks;
mod paste;
mod prompt;
mod stash;
mod text;
mod words;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use thiserror::Error;
use unicode_segmentation::UnicodeSegmentation;

pub use attachment::{
    attachment_label, deduplicate_images, keep_unmentioned, normalize_prompt_content,
};
pub use command::{Outcome, command_names};
pub use compose::{Composer, Draft, Drafts, append_prompt, prompt_offset_index, remove_prompt};
pub use document::Part;
pub use history::{History, HistoryNavigator, MAX_HISTORY_ENTRIES, parse_history};
pub use layout::WrapMode;
pub use paste::PasteMode;
pub use prompt::{PastedSource, PastedText, Prompt, parse_prompt, same_entry};
pub use stash::{MAX_STASH_ENTRIES, Stash, StashEntry, parse_stash};
pub use text::{TAB_WIDTH, cells_before};

use document::Document;
use marks::Toward;

#[derive(Debug, Error)]
pub enum EditorError {
    #[error("unknown editor command: {0}")]
    UnknownCommand(String),
    #[error("could not access the prompt file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// One undoable operation: the text it replaced, the cursor before it, and the summaries on
/// the other side of it.
#[derive(Clone, Debug)]
struct Change {
    start: usize,
    removed: String,
    inserted: String,
    cursor: usize,
    parts: Vec<Part>,
}

/// A selection in cells, as OpenTUI keeps it: it stays on the same cells when the text
/// changes without clearing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    anchor: usize,
    start: usize,
    end: usize,
}

#[derive(Debug)]
pub struct Editor {
    document: Document,
    cursor: usize,
    selected: Option<Selection>,
    /// Column kept while moving up and down, in cells.
    desired_column: Option<usize>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// Soft-wrap width in cells. `None` means lines are never wrapped.
    wrap: Option<usize>,
    wrap_mode: WrapMode,
    /// Rows the box shows, and the first one shown. A selection made by a move only
    /// reaches the rows that were on screen before it.
    view_height: Option<usize>,
    scroll_top: usize,
    /// Set while a select starts over the ends a select without any extent left behind:
    /// OpenTUI then does not scroll to the cursor before it reads where the cursor is.
    unscrolled: bool,
    paste_mode: PasteMode,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            document: Document::default(),
            cursor: 0,
            selected: None,
            desired_column: None,
            undo: Vec::new(),
            redo: Vec::new(),
            wrap: None,
            wrap_mode: WrapMode::Word,
            view_height: None,
            scroll_top: 0,
            unscrolled: false,
            paste_mode: PasteMode::Summary,
        }
    }

    pub fn text(&self) -> &str {
        self.document.text()
    }

    /// Cursor as a byte offset.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn parts(&self) -> &[Part] {
        self.document.parts()
    }

    /// The selected byte range, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let selected = self.selected?;
        let start = text::byte_at_cells(self.text(), selected.start);
        let end = text::byte_at_cells(self.text(), selected.end);
        (start < end).then_some((start, end))
    }

    pub fn set_wrap_width(&mut self, width: Option<usize>) {
        self.wrap = width;
    }

    pub fn set_wrap_mode(&mut self, mode: WrapMode) {
        self.wrap_mode = mode;
    }

    pub fn set_view_height(&mut self, height: Option<usize>) {
        self.view_height = height;
        self.follow_cursor();
    }

    /// The first row on screen.
    pub fn scroll_top(&self) -> usize {
        self.scroll_top
    }

    /// The byte range of every screen row, and the cursor's row and column in
    /// cells, for the box that draws the text.
    pub fn screen(&self) -> (Vec<std::ops::Range<usize>>, (usize, usize)) {
        let rows = layout::rows(self.text(), self.wrap, self.wrap_mode);
        let row = layout::row_of(&rows, self.cursor);
        let column = rows.get(row).map_or(0, |found| {
            let end = self.cursor.max(found.start);
            text::cells_before(self.text(), end) - text::cells_before(self.text(), found.start)
        });
        (rows.iter().map(|row| row.start..row.end).collect(), (row, column))
    }

    pub fn set_paste_mode(&mut self, mode: PasteMode) {
        self.paste_mode = mode;
    }

    /// Replaces the whole text, as the prompt does when it restores a history entry. Like
    /// OpenTUI's setText, this clears the undo history and the summaries.
    pub fn set_text(&mut self, text: &str) {
        self.document.set_text(text);
        self.cursor = text.len();
        self.selected = None;
        self.desired_column = None;
        self.undo.clear();
        self.redo.clear();
    }

    /// Types one key's worth of text. Control characters are ignored, as the key layer does for
    /// typed keys. Each call is one undo step.
    pub fn insert_char(&mut self, grapheme: &str) {
        if grapheme.is_empty() || grapheme.chars().any(char::is_control) {
            return;
        }
        self.insert_text(grapheme);
    }

    /// Types each grapheme of `text` as its own key press.
    pub fn type_text(&mut self, text: &str) {
        for grapheme in text.graphemes(true) {
            self.insert_char(grapheme);
        }
    }

    /// Inserts text as it is, over the selection if there is one. Over a selection OpenTUI
    /// records two undo steps: the removal, then the insert.
    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        // Ends without any extent are not a selection, and typing leaves them be.
        let had = self.has_selection();
        match self.selected_range() {
            Some(Some((start, end))) => {
                self.apply(start, end, "");
                self.apply(start, start, text);
            }
            // A selection that no longer fits the text is left alone.
            _ => self.apply(self.cursor, self.cursor, text),
        }
        if had {
            self.selected = None;
        }
        self.keep_outside(Toward::Nearer);
        self.follow_cursor();
    }

    /// Attaches a file as a chip, such as `[Image 1]`, and a space. Returns false for a file
    /// that is not shown as a chip.
    pub fn attach(&mut self, mut file: Value) -> bool {
        let Some(label) = attachment_label(&self.files(), &file) else {
            return false;
        };
        let start_cells = text::cells_before(self.text(), self.cursor);
        self.insert_text(&format!("{label} "));
        let start = text::byte_at_cells(self.text(), start_cells);
        let end = text::byte_at_cells(self.text(), start_cells + label.len());
        if let Some(object) = file.as_object_mut() {
            object.insert("mention".to_owned(), json!({ "text": label }));
        }
        let file = Some(Arc::new(file));
        self.document.push_part(Part { start, end, text: label.as_str().into(), label, file });
        true
    }

    /// The attached files whose chips are still in the text, with their cell ranges.
    pub fn files(&self) -> Vec<Value> {
        let text = self.text();
        self.document
            .parts()
            .iter()
            .filter_map(|part| {
                let mut file = Value::clone(part.file.as_ref()?);
                let mention = file.get_mut("mention")?.as_object_mut()?;
                mention.insert("start".to_owned(), text::cells_before(text, part.start).into());
                mention.insert("end".to_owned(), text::cells_before(text, part.end).into());
                Some(file)
            })
            .collect()
    }

    /// Deletes the selected text, if any. Returns whether there was a selection; one that
    /// reaches past the end of the text is not deleted.
    pub fn delete_selection(&mut self) -> bool {
        match self.selected_range() {
            Some(Some((start, end))) => {
                self.apply(start, end, "");
                self.selected = None;
                self.follow_cursor();
                true
            }
            Some(None) => true,
            None => false,
        }
    }

    fn has_selection(&self) -> bool {
        self.selected.is_some_and(|selected| selected.start < selected.end)
    }

    /// `None` without a selection, `Some(None)` when it reaches past the end of the text.
    fn selected_range(&self) -> Option<Option<(usize, usize)>> {
        let selected = self.selected.filter(|selected| selected.start < selected.end)?;
        let total = text::cells_before(self.text(), self.text().len());
        Some((selected.end <= total).then(|| {
            (
                text::byte_at_cells(self.text(), selected.start),
                text::byte_at_cells(self.text(), selected.end),
            )
        }))
    }

    /// Undoes the last operation. Returns false when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        self.clear_selection();
        let Some(mut change) = self.undo.pop() else {
            return false;
        };
        let end = change.start + change.inserted.len();
        let now = self.document.parts().to_vec();
        self.document.splice(change.start, end, &change.removed);
        self.document.restore_parts(std::mem::replace(&mut change.parts, now));
        std::mem::swap(&mut self.cursor, &mut change.cursor);
        self.desired_column = None;
        self.redo.push(change);
        true
    }

    /// Redoes the last undone operation. Returns false when there is nothing to redo.
    pub fn redo(&mut self) -> bool {
        self.clear_selection();
        let Some(mut change) = self.redo.pop() else {
            return false;
        };
        let end = change.start + change.removed.len();
        let now = self.document.parts().to_vec();
        self.document.splice(change.start, end, &change.inserted);
        self.document.restore_parts(std::mem::replace(&mut change.parts, now));
        std::mem::swap(&mut self.cursor, &mut change.cursor);
        self.desired_column = None;
        self.undo.push(change);
        true
    }

    /// The text with every summary replaced by the text it stands for. A submit sends this.
    pub fn expanded_text(&self) -> String {
        let text = self.document.text();
        let mut output = String::with_capacity(text.len());
        let mut copied = 0;
        for part in self.document.parts() {
            if part.start < copied {
                continue;
            }
            output.push_str(&text[copied..part.start]);
            output.push_str(&part.text);
            copied = part.end;
        }
        output.push_str(&text[copied..]);
        output
    }

    /// Runs a command by its name from the key table.
    pub fn command(&mut self, name: &str) -> Result<Outcome, EditorError> {
        let outcome = command::run(self, name);
        self.follow_cursor();
        outcome
    }

    /// What a command can change on screen, to tell whether it did anything.
    fn view_state(&self) -> (usize, usize, usize, Option<(usize, usize)>) {
        (self.cursor, self.text().len(), self.redo.len(), self.selection())
    }

    /// Records one change: `start..end` becomes `with`, and the cursor ends after it.
    fn apply(&mut self, start: usize, end: usize, with: &str) {
        let parts = self.document.parts().to_vec();
        let removed = self.document.splice(start, end, with);
        self.undo.push(Change {
            start,
            removed,
            inserted: with.to_string(),
            cursor: self.cursor,
            parts,
        });
        self.redo.clear();
        self.cursor = start + with.len();
        self.desired_column = None;
    }

    /// Deletes `start..end`, if it is not empty. Returns whether it deleted anything.
    fn delete_range(&mut self, start: usize, end: usize) -> bool {
        if start >= end {
            return false;
        }
        self.apply(start, end, "");
        true
    }

    /// Selects a byte range, as the prompt does before it expands a summary.
    fn select_range(&mut self, start: usize, end: usize) {
        let (start, end) =
            (text::cells_before(self.text(), start), text::cells_before(self.text(), end));
        self.selected = Some(Selection { anchor: start, start, end });
    }

    fn clear_selection(&mut self) {
        if let Some(selected) = self.selected.take()
            && selected.start != selected.end
        {
            self.keep_outside(Toward::Nearer);
        }
    }

    /// A plain move over a selection goes to its near edge and takes no further step.
    fn collapse_selection(&mut self, to_end: bool) -> bool {
        if !self.has_selection() {
            return false;
        }
        let Some(selected) = self.selected else {
            return false;
        };
        let cells = if to_end { selected.end } else { selected.start };
        self.cursor = text::byte_at_cells(self.text(), cells);
        self.selected = None;
        self.desired_column = None;
        self.keep_outside(if to_end { Toward::End } else { Toward::Start });
        true
    }

    fn before_move(&mut self, select: bool) {
        if !select {
            self.clear_selection();
        } else if !self.has_selection() {
            let left_over = self.selected.is_some();
            let at = text::cells_before(self.text(), self.screen_point());
            self.selected = Some(Selection { anchor: at, start: at, end: at });
            self.unscrolled = left_over;
        }
    }

    /// Moves the focus of the selection to the cursor, as OpenTUI does from the cell the
    /// cursor is drawn at. The range covers the grapheme at its larger end.
    fn after_move(&mut self, select: bool) {
        if !select {
            self.keep_outside(Toward::Nearer);
            return;
        }
        let Some(anchor) = self.selected.map(|selected| selected.anchor) else {
            return;
        };
        self.cursor = self.screen_point();
        self.unscrolled = false;
        let text = self.text();
        let focus = text::cells_before(text, self.cursor);
        let (start, mut end) = (anchor.min(focus), anchor.max(focus));
        if start != end {
            let byte = text::byte_at_cells(text, end);
            if byte < text.len() && !text[byte..].starts_with('\n') {
                end = text::cells_before(text, text::next_boundary(text, byte));
            }
        }
        self.selected = Some(Selection { anchor, start, end });
        self.keep_outside(Toward::Nearer);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_undo_are_one_step_per_key() {
        let mut editor = Editor::new();
        editor.type_text("abc");
        assert!(editor.undo());
        assert_eq!(editor.text(), "ab");
        assert!(editor.redo());
        assert_eq!(editor.text(), "abc");
    }

    #[test]
    fn unknown_command_is_an_error_not_a_panic() {
        let mut editor = Editor::new();
        assert!(editor.command("input.nothing").is_err());
    }
}
