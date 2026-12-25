//! Streamed text arrives in pieces of any size. They are collected into whole lines, so that what
//! is stored can be searched for secrets, and so that the log gets fewer, larger records.

use yukioshi_agent_protocol::EventBody;

/// A line without an end is passed on once it is this long.
const LINE_BYTES: usize = 8 * 1024;

#[derive(Default)]
pub struct Lines {
    parent_tool: Option<String>,
    thinking: bool,
    text: String,
}

/// A piece that is ready to be recorded.
pub type Piece = (Option<String>, EventBody);

impl Lines {
    /// Adds a delta and returns what became ready.
    pub fn push(&mut self, parent_tool: Option<String>, thinking: bool, delta: &str) -> Vec<Piece> {
        let mut ready = Vec::new();
        if (&parent_tool, thinking) != (&self.parent_tool, self.thinking) {
            ready.extend(self.flush());
            self.parent_tool = parent_tool;
            self.thinking = thinking;
        }
        self.text.push_str(delta);
        // A delta can hold several lines, and a long line after a newline: all of them are ready.
        while let Some(cut) = self.cut() {
            let rest = self.text.split_off(cut);
            let done = std::mem::replace(&mut self.text, rest);
            ready.push(self.piece(done));
        }
        ready
    }

    /// Where the held text can be cut: after its last newline, or once it is a whole line long at
    /// its last space, so that no key is cut in two.
    fn cut(&self) -> Option<usize> {
        match self.text.rfind('\n') {
            Some(end) => Some(end + 1),
            None if self.text.len() < LINE_BYTES => None,
            None => Some(self.text.rfind(' ').map_or(self.text.len(), |space| space + 1)),
        }
    }

    /// Everything still held back.
    pub fn flush(&mut self) -> Option<Piece> {
        if self.text.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.text);
        Some(self.piece(text))
    }

    fn piece(&self, delta: String) -> Piece {
        let body =
            if self.thinking { EventBody::Thinking { delta } } else { EventBody::Text { delta } };
        (self.parent_tool.clone(), body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(pieces: &[Piece]) -> String {
        pieces
            .iter()
            .filter_map(|(_, body)| match body {
                EventBody::Text { delta } => Some(delta.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_long_line_after_a_newline_is_passed_on_with_the_delta() {
        let mut lines = Lines::default();
        let long = "x".repeat(LINE_BYTES + 10);
        let ready = lines.push(None, false, &format!("short\n{long}"));
        assert_eq!(text_of(&ready), format!("short\n{long}"));
        assert!(lines.flush().is_none());
    }
}
