//! The text being edited and the pasted summaries inside it.
//!
//! Every change goes through [`Document::replace`], which also moves or drops the summaries it
//! touches, so a summary always names the text it stands for.

use std::sync::Arc;

/// A pasted block shown as a short label, such as `[Pasted ~3 lines]`, that stands for `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// Byte range of the label in the document.
    pub start: usize,
    pub end: usize,
    pub label: String,
    /// The full pasted text, put back in place of the label on submit.
    pub text: Arc<str>,
    /// Set for the chip of an attached file, which is sent as it stands.
    pub file: Option<Arc<serde_json::Value>>,
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    text: String,
    parts: Vec<Part>,
}

impl Document {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    pub fn push_part(&mut self, part: Part) {
        let at = self.parts.partition_point(|other| other.start <= part.start);
        self.parts.insert(at, part);
    }

    pub fn restore_parts(&mut self, parts: Vec<Part>) {
        self.parts = parts;
    }

    /// Replaces `start..end` with `with` and returns the text that was removed. Summaries that
    /// overlap the range are dropped, and summaries after it move by the change in length.
    /// The caller passes boundaries that sit on character boundaries.
    pub fn splice(&mut self, start: usize, end: usize, with: &str) -> String {
        let removed = self.text[start..end].to_string();
        self.text.replace_range(start..end, with);
        let removed_len = end - start;
        self.parts.retain_mut(|part| {
            if part.end <= start {
                return true;
            }
            if part.start >= end {
                part.start = shifted(part.start, removed_len, with.len());
                part.end = shifted(part.end, removed_len, with.len());
                return true;
            }
            false
        });
        removed
    }

    /// Replaces the whole text and forgets every summary.
    pub fn set_text(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        self.parts.clear();
    }
}

/// A position after the replaced range moves by the difference in length. It is never before
/// the range's end, so the subtraction cannot underflow.
fn shifted(position: usize, removed: usize, inserted: usize) -> usize {
    position - removed + inserted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_after_an_edit_move_and_overlapping_ones_are_dropped() {
        let mut document = Document::default();
        document.set_text("[Pasted ~3 lines] tail");
        document.push_part(Part {
            start: 0,
            end: 17,
            label: "[Pasted ~3 lines]".to_string(),
            text: "a\nb\nc".into(),
            file: None,
        });
        document.splice(18, 18, "x");
        assert_eq!(document.parts().len(), 1);
        document.splice(5, 6, "");
        assert!(document.parts().is_empty());
    }
}
