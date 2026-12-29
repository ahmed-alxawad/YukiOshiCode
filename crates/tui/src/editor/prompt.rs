//! The prompt record kept in the history and stash files, one JSON object per line.
//!
//! Field names and shapes follow the TypeScript PromptInfo (packages/tui/src/prompt/history.tsx),
//! so both programs can read the same files. Fields this crate does not know are kept as they are.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Editor, text};

/// A pasted summary as the history records it. `start` and `end` are cells, one per line break,
/// as the TypeScript prompt measures them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastedText {
    pub text: String,
    pub source: PastedSource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastedSource {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub text: String,
    pub pasted: Vec<PastedText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<Value>>,
    /// Fields this crate does not read, kept so a rewrite does not drop them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Prompt {
    /// An empty prompt with no summaries.
    pub fn empty() -> Self {
        Self {
            text: String::new(),
            pasted: Vec::new(),
            mode: None,
            files: None,
            agents: None,
            skills: None,
            extra: Map::new(),
        }
    }

    /// The prompt the editor holds now, with its summaries in cells.
    pub fn from_editor(editor: &Editor, mode: Option<String>) -> Self {
        let text = editor.text();
        let pasted = editor
            .parts()
            .iter()
            .filter(|part| part.file.is_none())
            .map(|part| PastedText {
                text: part.text.to_string(),
                source: PastedSource {
                    start: text::cells_before(text, part.start),
                    end: text::cells_before(text, part.end),
                    text: part.label.clone(),
                },
            })
            .collect();
        let files = Some(editor.files()).filter(|files| !files.is_empty());
        Self { text: text.to_string(), pasted, mode, files, ..Self::empty() }
    }
}

/// Reads one prompt from a parsed JSON value, as the TypeScript parsePromptInfo does. Returns
/// `None` when the text or the summary list is missing. A file the server read from its own
/// machine gets the server it came from, `""` when that is not known.
pub fn parse_prompt(value: &Value) -> Option<Prompt> {
    let mut prompt: Prompt = serde_json::from_value(value.clone()).ok()?;
    prompt.files = prompt.files.map(|files| files.into_iter().map(mark_server_file).collect());
    Some(prompt)
}

/// Whether two prompts are the same entry, compared as JSON text as the history does. The history
/// only checks the last entry, so an identical prompt sent twice is kept once.
pub fn same_entry(previous: Option<&Prompt>, next: &Prompt) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    match (serde_json::to_string(previous), serde_json::to_string(next)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// A file uri with no local path and no `@` mention names a file on the server's machine. Such a
/// file keeps the server it came from; an entry written before that was recorded gets `""`.
fn mark_server_file(mut file: Value) -> Value {
    if !is_server_file(&file) {
        return file;
    }
    if let Some(object) = file.as_object_mut() {
        let known = matches!(object.get("server"), Some(value) if !value.is_null());
        if !known {
            object.insert("server".to_string(), Value::String(String::new()));
        }
    }
    file
}

fn is_server_file(file: &Value) -> bool {
    let Some(uri) = file.get("uri").and_then(Value::as_str) else {
        return false;
    };
    let has_path = match file.get("path") {
        None | Some(Value::Null) => false,
        Some(Value::String(path)) => !path.is_empty(),
        Some(_) => true,
    };
    let mentioned = file
        .pointer("/mention/text")
        .and_then(Value::as_str)
        .is_some_and(|mention| mention.starts_with('@'));
    uri.starts_with("file:") && !has_path && !mentioned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let value: Value = serde_json::from_str(r#"{"text":"hi","pasted":[],"extra":1}"#).unwrap();
        let prompt = parse_prompt(&value).unwrap();
        assert_eq!(
            serde_json::to_string(&prompt).unwrap(),
            r#"{"text":"hi","pasted":[],"extra":1}"#
        );
    }

    #[test]
    fn a_missing_summary_list_is_rejected() {
        let value: Value = serde_json::from_str(r#"{"text":"hi"}"#).unwrap();
        assert!(parse_prompt(&value).is_none());
    }
}
