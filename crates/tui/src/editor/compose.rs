//! Prompts put together and taken apart again, and the drafts kept while a session view is
//! not on screen. Port of appendPrompt and removePrompt (packages/tui/src/prompt/history.tsx)
//! and of component/prompt/draft-stash.ts. Text positions are bytes; the ranges of the parts
//! are cells, as in the history file.

use std::collections::HashMap;

use serde_json::Value;

use super::text::{byte_at_cells, cells_before};
use super::{PastedText, Prompt};

/// Cells a text takes, one per line break.
fn measure(text: &str) -> usize {
    cells_before(text, text.len())
}

/// The byte of the last grapheme boundary whose cell offset is at most `offset`.
pub fn prompt_offset_index(text: &str, offset: usize) -> usize {
    byte_at_cells(text, offset)
}

fn mention_range(item: &Value) -> Option<(usize, usize)> {
    let mention = item.get("mention")?;
    let at = |key| mention.get(key)?.as_u64().and_then(|value| usize::try_from(value).ok());
    Some((at("start")?, at("end")?))
}

fn with_mention(mut item: Value, (start, end): (usize, usize)) -> Value {
    if let Some(mention) = item.get_mut("mention").and_then(Value::as_object_mut) {
        mention.insert("start".to_owned(), start.into());
        mention.insert("end".to_owned(), end.into());
    }
    item
}

fn joined_items(first: &Option<Vec<Value>>, next: &Option<Vec<Value>>, shift: usize) -> Vec<Value> {
    let moved = next.iter().flatten().map(|item| match mention_range(item) {
        Some((start, end)) => with_mention(item.clone(), (start + shift, end + shift)),
        None => item.clone(),
    });
    first.iter().flatten().cloned().chain(moved).collect()
}

/// `following` below `prompt`, with an empty line between them.
pub fn append_prompt(prompt: &Prompt, following: &Prompt) -> Prompt {
    let mut text =
        if prompt.text.is_empty() { String::new() } else { format!("{}\n\n", prompt.text) };
    let offset = measure(&text);
    text.push_str(&following.text);
    let moved = following.pasted.iter().map(|part| {
        let mut part = part.clone();
        part.source.start += offset;
        part.source.end += offset;
        part
    });
    Prompt {
        text,
        files: Some(joined_items(&prompt.files, &following.files, offset)),
        agents: Some(joined_items(&prompt.agents, &following.agents, offset)),
        skills: Some(joined_items(&prompt.skills, &following.skills, offset)),
        pasted: prompt.pasted.iter().cloned().chain(moved).collect(),
        ..Prompt::empty()
    }
}

/// What a removal does to the cell ranges of the parts that stay.
struct Cut<'a> {
    old: &'a str,
    new: &'a str,
    /// Bytes of the old text where the removed text ends.
    end: usize,
    /// Bytes of the new text where what followed the removed text now starts.
    rest: usize,
    from: usize,
    to: usize,
}

impl Cut<'_> {
    /// `None` for a range that overlaps the removed text, which goes with it.
    fn range(&self, (start, end): (usize, usize)) -> Option<(usize, usize)> {
        if start < self.to && end > self.from {
            return None;
        }
        if start < self.from {
            return Some((start, end));
        }
        let moved = |offset| {
            let old_index = prompt_offset_index(self.old, offset);
            let new_index = self.rest + old_index.saturating_sub(self.end);
            cells_before(self.new, new_index)
        };
        Some((moved(start), moved(end)))
    }

    fn items(&self, items: &Option<Vec<Value>>) -> Option<Vec<Value>> {
        let items = items.as_ref()?;
        let kept = items.iter().filter_map(|item| match mention_range(item) {
            Some(range) => self.range(range).map(|range| with_mention(item.clone(), range)),
            None => Some(item.clone()),
        });
        Some(kept.collect())
    }

    fn pasted(&self, pasted: &[PastedText]) -> Vec<PastedText> {
        pasted
            .iter()
            .filter_map(|part| {
                let (start, end) = self.range((part.source.start, part.source.end))?;
                let mut part = part.clone();
                part.source.start = start;
                part.source.end = end;
                Some(part)
            })
            .collect()
    }
}

/// Takes out a prompt that was appended at byte `at`, leaving what was typed after it. The
/// prompt is returned unchanged when the text is no longer there.
pub fn remove_prompt(prompt: &Prompt, removed: &Prompt, at: usize) -> Prompt {
    let end = at + removed.text.len();
    if removed.text.is_empty() || prompt.text.get(at..end) != Some(removed.text.as_str()) {
        return prompt.clone();
    }
    let separator = at >= 2 && prompt.text.get(at - 2..at) == Some("\n\n");
    let start = if separator { at - 2 } else { at };
    let (prefix, suffix) = (&prompt.text[..start], &prompt.text[end..]);
    let glue = !prefix.is_empty()
        && !suffix.is_empty()
        && !prefix.ends_with('\n')
        && !suffix.starts_with('\n');
    let joiner = if glue { "\n\n" } else { "" };
    let text = format!("{prefix}{joiner}{suffix}");
    let cut = Cut {
        old: &prompt.text,
        new: &text,
        end,
        rest: start + joiner.len(),
        from: cells_before(&prompt.text, start),
        to: cells_before(&prompt.text, end),
    };
    let files = cut.items(&prompt.files);
    let agents = cut.items(&prompt.agents);
    let skills = cut.items(&prompt.skills);
    let pasted = cut.pasted(&prompt.pasted);
    Prompt { text, files, agents, skills, pasted, ..prompt.clone() }
}

/// An unsent prompt of a session, and where its cursor was. No cursor means the end.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub prompt: Prompt,
    pub cursor: Option<usize>,
}

/// The mounted prompt box of a session.
pub trait Composer {
    fn current(&self) -> Prompt;
    /// Shows a prompt, in the normal (not shell) mode.
    fn set(&mut self, prompt: Prompt);
}

/// One unsent draft per session, and the prompts an undo appended so that a redo can take
/// them back. A session without an id is the start screen.
#[derive(Debug, Default)]
pub struct Drafts {
    by_session: HashMap<Option<String>, Draft>,
    restored: HashMap<String, Vec<(Prompt, usize)>>,
}

impl Drafts {
    /// Takes the draft out, so that an old copy never covers newer input.
    pub fn take(&mut self, session: Option<&str>) -> Option<Draft> {
        self.by_session.remove(&session.map(str::to_owned))
    }

    pub fn save(&mut self, session: Option<&str>, draft: Draft) {
        self.by_session.insert(session.map(str::to_owned), draft);
    }

    /// Appends a prompt that comes back from an undo to the session's prompt box if it is on
    /// screen, else to its draft. `redoable` records it for `clear_restored`.
    pub fn append(
        &mut self,
        session: &str,
        prompt: Prompt,
        composer: Option<&mut dyn Composer>,
        redoable: bool,
    ) {
        let after = |before: &Prompt| {
            if before.text.is_empty() { 0 } else { before.text.len() + 2 }
        };
        let at = match composer {
            Some(composer) => {
                let before = composer.current();
                composer.set(append_prompt(&before, &prompt));
                after(&before)
            }
            None => {
                let draft = self.take(Some(session)).map(|draft| draft.prompt);
                let at = draft.as_ref().map_or(0, after);
                let next = match draft {
                    Some(draft) => append_prompt(&draft, &prompt),
                    None => prompt.clone(),
                };
                self.save(Some(session), Draft { prompt: next, cursor: None });
                at
            }
        };
        if redoable {
            self.restored.entry(session.to_owned()).or_default().push((prompt, at));
        }
    }

    /// Drops the redo record after a submit or clear.
    pub fn forget_restored(&mut self, session: &str) {
        self.restored.remove(session);
    }

    /// Takes back the prompts a redo restored, newest first, keeping what was typed after them.
    pub fn clear_restored(&mut self, session: &str, composer: Option<&mut dyn Composer>) {
        let Some(entries) = self.restored.remove(session) else {
            return;
        };
        let clear = |current: Prompt| {
            entries
                .iter()
                .rev()
                .fold(current, |prompt, (removed, at)| remove_prompt(&prompt, removed, *at))
        };
        if let Some(composer) = composer {
            let current = composer.current();
            let next = clear(current.clone());
            if next != current {
                composer.set(next);
            }
        } else if let Some(draft) = self.take(Some(session)) {
            let prompt = clear(draft.prompt);
            self.save(Some(session), Draft { prompt, cursor: draft.cursor });
        }
    }
}
