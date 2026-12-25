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
        let cut = match self.text.rfind('\n') {
            Some(end) => end + 1,
            None if self.text.len() < LINE_BYTES => 0,
            // Break at a space, where no key can be cut in two.
            None => self.text.rfind(' ').map_or(self.text.len(), |space| space + 1),
        };
        if cut > 0 {
            let rest = self.text.split_off(cut);
            let done = std::mem::replace(&mut self.text, rest);
            ready.push(self.piece(done));
        }
        ready
    }

    /// The whole words held back, so that a slow line still shows up.
    pub fn flush_words(&mut self) -> Option<Piece> {
        let cut = self.text.rfind(' ')? + 1;
        let rest = self.text.split_off(cut);
        let done = std::mem::replace(&mut self.text, rest);
        Some(self.piece(done))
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
