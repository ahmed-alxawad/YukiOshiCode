//! Prompt history: the last prompts sent, kept in a JSON Lines file, and the up and down keys
//! that walk through them. Port of packages/tui/src/prompt/history.tsx. The file path is given
//! by the caller (the state folder of the app).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{EditorError, Prompt, parse_prompt, same_entry};

/// Entries kept in the file. Older ones are dropped when a new one would pass the limit.
pub const MAX_HISTORY_ENTRIES: usize = 50;

/// Reads history lines. Empty lines and lines that are not a prompt are skipped, and only the
/// last `MAX_HISTORY_ENTRIES` are kept.
pub fn parse_history(text: &str) -> Vec<Prompt> {
    let entries: Vec<Prompt> = text
        .split('\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|value| parse_prompt(&value))
        .collect();
    keep_last(entries, MAX_HISTORY_ENTRIES)
}

/// Drops the oldest items so that at most `limit` remain.
pub(super) fn keep_last<T>(mut items: Vec<T>, limit: usize) -> Vec<T> {
    if items.len() > limit {
        let excess = items.len() - limit;
        items.drain(..excess);
    }
    items
}

/// The history file and the entries read from it.
#[derive(Debug)]
pub struct History {
    path: PathBuf,
    entries: Vec<Prompt>,
}

impl History {
    /// Reads the file. A missing or unreadable file is an empty history. Valid entries are
    /// written back, which repairs damaged lines and applies the limit.
    pub fn load(path: &Path) -> Self {
        let text = fs::read_to_string(path).unwrap_or_default();
        let entries = parse_history(&text);
        let history = Self { path: path.to_path_buf(), entries };
        if !history.entries.is_empty() {
            // A failed repair leaves the file as it was; the entries are still in memory.
            let _ = write_lines(&history.path, &history.entries);
        }
        history
    }

    pub fn entries(&self) -> &[Prompt] {
        &self.entries
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds a prompt unless it is the same as the last one. When the limit is passed the file is
    /// rewritten, otherwise the line is appended.
    pub fn append(&mut self, prompt: Prompt) -> Result<(), EditorError> {
        if same_entry(self.entries.last(), &prompt) {
            return Ok(());
        }
        self.entries.push(prompt);
        if self.entries.len() > MAX_HISTORY_ENTRIES {
            let excess = self.entries.len() - MAX_HISTORY_ENTRIES;
            self.entries.drain(..excess);
            return write_lines(&self.path, &self.entries);
        }
        let Some(last) = self.entries.last() else {
            return Ok(());
        };
        let line = serde_json::to_string(last).unwrap_or_default();
        append_line(&self.path, &line)
    }
}

fn io_error(path: &Path, source: std::io::Error) -> EditorError {
    EditorError::Io { path: path.to_path_buf(), source }
}

fn write_lines(path: &Path, entries: &[Prompt]) -> Result<(), EditorError> {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&serde_json::to_string(entry).unwrap_or_default());
        text.push('\n');
    }
    write_atomic(path, &text)
}

fn append_line(path: &Path, line: &str) -> Result<(), EditorError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| io_error(path, source))?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| io_error(path, source))?;
    file.write_all(format!("{line}\n").as_bytes()).map_err(|source| io_error(path, source))
}

/// Writes through a temporary file in the same folder, then renames it over the old one, so a
/// reader sees the old or the new content and never half of it.
pub(super) fn write_atomic(path: &Path, text: &str) -> Result<(), EditorError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| io_error(path, source))?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, text).map_err(|source| io_error(path, source))?;
    fs::rename(&temporary, path).map_err(|source| {
        let _ = fs::remove_file(&temporary);
        io_error(path, source)
    })
}

/// Walks the history with the up and down keys. The text being typed when the walk starts is
/// kept as a draft and comes back when the walk returns to the newest position.
#[derive(Debug, Default)]
pub struct HistoryNavigator {
    /// 0 is the draft; -1 is the newest entry, -2 the one before, and so on.
    index: isize,
    draft: Option<Prompt>,
}

impl HistoryNavigator {
    /// Forgets the position and the draft. Called after a submit or a clear.
    pub fn reset(&mut self) {
        self.index = 0;
        self.draft = None;
    }

    /// Moves one step: `direction` is -1 for older (up) and 1 for newer (down). `input` is the
    /// text on screen and `current` gives the whole prompt to keep as the draft. Returns the
    /// prompt to show, or `None` when the step is not possible.
    pub fn move_by(
        &mut self,
        entries: &[Prompt],
        direction: isize,
        input: &str,
        current: impl FnOnce() -> Prompt,
    ) -> Option<Prompt> {
        let count = isize::try_from(entries.len()).unwrap_or(isize::MAX);
        let next = self.index.checked_add(direction)?;
        if next < -count || next > 0 {
            return None;
        }
        if self.index < 0 && !input.is_empty() {
            let newest = usize::try_from(count + self.index).ok()?;
            if entries.get(newest)?.text != input {
                return None;
            }
        }
        if self.index == 0 {
            let mut draft = current();
            draft.text = input.to_string();
            self.draft = Some(draft);
        }
        self.index = next;
        if next == 0 {
            return self.draft.take();
        }
        let position = usize::try_from(count + next).ok()?;
        entries.get(position).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str) -> Prompt {
        Prompt { text: text.to_string(), ..Prompt::empty() }
    }

    #[test]
    fn walking_back_and_forth_returns_the_draft() {
        let entries = vec![prompt("first"), prompt("second")];
        let mut navigator = HistoryNavigator::default();
        let up = navigator.move_by(&entries, -1, "draft", || prompt(""));
        assert_eq!(up.map(|p| p.text), Some("second".to_string()));
        let down = navigator.move_by(&entries, 1, "second", || prompt(""));
        assert_eq!(down.map(|p| p.text), Some("draft".to_string()));
        assert!(navigator.move_by(&entries, 1, "draft", || prompt("")).is_none());
    }

    #[test]
    fn a_damaged_line_is_skipped_and_the_limit_is_kept() {
        let mut text = String::from("not json\n\n");
        for index in 0..60 {
            text.push_str(&format!("{{\"text\":\"{index}\",\"pasted\":[]}}\n"));
        }
        let entries = parse_history(&text);
        assert_eq!(entries.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(entries[0].text, "10");
    }
}
