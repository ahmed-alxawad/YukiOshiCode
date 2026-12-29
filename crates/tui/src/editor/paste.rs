//! Paste rules of the prompt: line endings are made `\n`, and a long paste is shown as a short
//! label that is expanded again on submit. The rules follow pasteInputText in
//! packages/tui/src/component/prompt/index.tsx.

use unicode_segmentation::UnicodeSegmentation;

use super::{Editor, document::Part, text};

/// A paste of this many lines or more becomes a summary.
pub const SUMMARY_MIN_LINES: usize = 3;
/// A paste longer than this many UTF-16 units becomes a summary.
pub const SUMMARY_MIN_UNITS: usize = 150;

/// `Summary` shows long pastes as a label, as the prompt does by default. `Full` inserts them
/// as they are (the `prompt.paste` setting).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PasteMode {
    #[default]
    Summary,
    Full,
}

/// Turns `\r\n` and lone `\r` into `\n`, as terminals on Windows send them.
pub fn normalize_newlines(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

impl Editor {
    /// Pastes text the way the prompt does: line endings are normalised, and a long paste is
    /// shown as `[Pasted ~N lines]`. Pasting a summary's text again right after it expands it.
    pub fn paste(&mut self, raw: &str) {
        let normalized = normalize_newlines(raw);
        let content = normalized.trim();
        let lines = content.matches('\n').count() + 1;
        let long = content.encode_utf16().count() > SUMMARY_MIN_UNITS;
        if self.paste_mode == PasteMode::Full || (lines < SUMMARY_MIN_LINES && !long) {
            self.insert_text(&normalized);
            return;
        }
        if let Some((start, end)) = self.summary_before_cursor(content) {
            self.select_range(start, end);
            self.insert_text(content);
            return;
        }
        self.insert_summary(lines, content);
    }

    /// The summary whose text is `content` and which ends at the cursor, or with one cell
    /// between its end and the cursor, which is the space the prompt puts after a label.
    fn summary_before_cursor(&self, content: &str) -> Option<(usize, usize)> {
        let cursor = self.cursor;
        let text = self.document.text();
        self.document.parts().iter().find_map(|part| {
            if &*part.text != content || cursor < part.end {
                return None;
            }
            let gap = &text[part.end..cursor];
            let cells: usize = gap.graphemes(true).map(text::cells).sum();
            (gap.is_empty() || cells == 1).then_some((part.start, part.end))
        })
    }

    /// Inserts the label and a space, and remembers the label as a summary of `content`.
    /// As in the prompt, the mark starts where the cursor was before the insert.
    fn insert_summary(&mut self, lines: usize, content: &str) {
        let start_cells = text::cells_before(self.document.text(), self.cursor);
        let label = format!("[Pasted ~{lines} lines]");
        self.insert_text(&format!("{label} "));
        let text = self.document.text();
        let start = text::byte_at_cells(text, start_cells);
        let end = text::byte_at_cells(text, start_cells + label.len());
        self.document.push_part(Part { start, end, label, text: content.into(), file: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_and_lone_cr_become_newlines() {
        assert_eq!(normalize_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
    }

    #[test]
    fn three_lines_become_a_summary_that_expands_on_submit() {
        let mut editor = Editor::new();
        editor.paste("one\ntwo\nthree");
        assert_eq!(editor.text(), "[Pasted ~3 lines] ");
        assert_eq!(editor.expanded_text(), "one\ntwo\nthree ");
    }

    #[test]
    fn full_mode_inserts_the_paste_as_it_is() {
        let mut editor = Editor::new();
        editor.set_paste_mode(PasteMode::Full);
        editor.paste("one\ntwo\nthree");
        assert_eq!(editor.text(), "one\ntwo\nthree");
        assert!(editor.parts().is_empty());
    }
}
