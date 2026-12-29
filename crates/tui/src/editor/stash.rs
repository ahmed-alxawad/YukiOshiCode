//! The prompt stash: drafts put aside with a timestamp, kept in a JSON Lines file. Port of
//! packages/tui/src/prompt/stash.tsx. Each change reads the file, edits it and writes it back
//! through a temporary file, under the same lock directory the TypeScript `Flock` uses, so
//! two programs changing the stash at once do not lose an entry.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Number, Value, json};
use yukioshi_database::lock;

use super::history::{keep_last, write_atomic};
use super::{EditorError, Prompt, parse_prompt};

/// Entries kept in the stash file. The oldest are dropped past this.
pub const MAX_STASH_ENTRIES: usize = 50;

/// How long a change waits for another program that holds the stash.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, PartialEq)]
pub struct StashEntry {
    pub prompt: Prompt,
    pub timestamp: Number,
}

impl StashEntry {
    fn to_json_line(&self) -> String {
        let value = json!({
            "prompt": serde_json::to_value(&self.prompt).unwrap_or(Value::Null),
            "timestamp": self.timestamp,
        });
        value.to_string()
    }
}

/// Reads stash lines. A line that is not an entry is skipped, and only the last
/// `MAX_STASH_ENTRIES` are kept.
pub fn parse_stash(text: &str) -> Vec<StashEntry> {
    let entries: Vec<StashEntry> = text
        .split('\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|value| parse_entry(&value))
        .collect();
    keep_last(entries, MAX_STASH_ENTRIES)
}

fn parse_entry(value: &Value) -> Option<StashEntry> {
    let object = value.as_object()?;
    let prompt = parse_prompt(object.get("prompt")?)?;
    let Value::Number(timestamp) = object.get("timestamp")? else {
        return None;
    };
    Some(StashEntry { prompt, timestamp: timestamp.clone() })
}

/// The stash file at one path.
#[derive(Debug)]
pub struct Stash {
    path: PathBuf,
}

impl Stash {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The stashed prompts, oldest first. A missing file is an empty stash.
    pub fn list(&self) -> Result<Vec<StashEntry>, EditorError> {
        Ok(parse_stash(&self.read()?))
    }

    /// Stashes a prompt at the end. Returns whether the oldest entry was dropped to keep the limit.
    pub fn push(&self, prompt: Prompt, timestamp: Number) -> Result<bool, EditorError> {
        self.update(|entries| {
            entries.push(StashEntry { prompt, timestamp });
            entries.len() > MAX_STASH_ENTRIES
        })
    }

    /// Takes the newest entry out.
    pub fn pop(&self) -> Result<Option<StashEntry>, EditorError> {
        self.update(|entries| entries.pop())
    }

    /// Takes out the last entry equal to `entry`. Another process may have moved it since it was
    /// listed, so nothing is removed when it is not there.
    pub fn remove(&self, entry: &StashEntry) -> Result<Option<StashEntry>, EditorError> {
        self.update(|entries| {
            let index = entries.iter().rposition(|item| item == entry)?;
            Some(entries.remove(index))
        })
    }

    fn read(&self) -> Result<String, EditorError> {
        match fs::read_to_string(&self.path) {
            Ok(text) => Ok(text),
            Err(source) if source.kind() == ErrorKind::NotFound => Ok(String::new()),
            Err(source) => Err(EditorError::Io { path: self.path.clone(), source }),
        }
    }

    /// Reads, edits and writes back. The file is written only when its text changes.
    fn update<T>(&self, edit: impl FnOnce(&mut Vec<StashEntry>) -> T) -> Result<T, EditorError> {
        let locks = self.path.parent().unwrap_or(Path::new(".")).join("locks");
        let held = lock::acquire(&self.path.to_string_lossy(), &locks, LOCK_TIMEOUT)
            .map_err(|error| self.lock_error(&error))?;
        let text = self.read()?;
        let mut entries = parse_stash(&text);
        let value = edit(&mut entries);
        let kept = keep_last(entries, MAX_STASH_ENTRIES);
        let next: String = kept.iter().map(|entry| entry.to_json_line() + "\n").collect();
        if next != text {
            write_atomic(&self.path, &next)?;
        }
        held.release().map_err(|error| self.lock_error(&error))?;
        Ok(value)
    }

    fn lock_error(&self, error: &dyn std::fmt::Display) -> EditorError {
        let source = std::io::Error::other(error.to_string());
        EditorError::Io { path: self.path.clone(), source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_that_are_not_entries_are_skipped() {
        let text = concat!(
            r#"{"prompt":{"text":"kept","pasted":[]},"timestamp":5}"#,
            "\n",
            r#"{"prompt":{"text":"no time","pasted":[]}}"#,
            "\n",
            "{broken\n",
        );
        let entries = parse_stash(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].prompt.text, "kept");
        assert_eq!(entries[0].timestamp.to_string(), "5");
    }

    #[test]
    fn changes_from_many_threads_are_all_kept() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("prompt-stash.jsonl");
        std::thread::scope(|scope| {
            for number in 0..8 {
                let stash = Stash::new(&path);
                scope.spawn(move || {
                    let prompt = Prompt { text: number.to_string(), ..Prompt::empty() };
                    stash.push(prompt, Number::from(number)).unwrap();
                });
            }
        });
        assert_eq!(Stash::new(&path).list().unwrap().len(), 8);
    }

    #[test]
    fn push_pop_and_remove_round_trip_through_a_file() {
        let directory = tempfile::tempdir().unwrap();
        let stash = Stash::new(directory.path().join("prompt-stash.jsonl"));
        let first = StashEntry {
            prompt: Prompt { text: "one".to_string(), ..Prompt::empty() },
            timestamp: Number::from(1),
        };
        let second = StashEntry {
            prompt: Prompt { text: "two".to_string(), ..Prompt::empty() },
            timestamp: Number::from(2),
        };
        assert!(!stash.push(first.prompt.clone(), first.timestamp.clone()).unwrap());
        assert!(!stash.push(second.prompt.clone(), second.timestamp.clone()).unwrap());
        assert_eq!(stash.remove(&first).unwrap(), Some(first.clone()));
        assert_eq!(stash.pop().unwrap(), Some(second));
        assert!(stash.list().unwrap().is_empty());
    }
}
