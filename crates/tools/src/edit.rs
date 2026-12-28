//! The edit tool: replaces exact text in a file, matched the way the Read tool shows the file.

mod endings;
mod hint;
mod matching;
mod text;

use crate::diff::{self, Status};
use crate::file::{self, INVALID_UTF8, State, Text};
use crate::host::{Ask, Context};
use crate::output::{ToolError, ToolOutput};
use crate::write::{authorize_edit, commit, resolve_file};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;
use std::path::Path;

pub const DESCRIPTION: &str = "Edit the contents of a file by finding and replacing exact text. When editing text from Read output, preserve the exact indentation (tabs or spaces) and omit the line-number prefix, such as `1: `. Never include the prefix in oldString or newString. Write line breaks as \\n; the file's existing CRLF or LF line endings are matched and preserved. To change line endings themselves, make oldString and newString differ only in \\r; that edit applies to the exact bytes. If there is no exact match, the edit retries while ignoring typographic quote, dash, and space variants, then trailing whitespace on each line. The edit fails if oldString is not found. By default, oldString must identify a UNIQUE location. Multiple matches FAIL unless replaceAll is true. Add more surrounding context to disambiguate, or set replaceAll to true to replace every occurrence. Use replaceAll when the change should apply to every occurrence, such as renaming a variable.";

/// The input the model gives the edit tool.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditInput {
    pub path: String,
    pub old_string: String,
    pub new_string: String,
    #[serde(default)]
    pub replace_all: Option<bool>,
}

/// The JSON schema of the input the model sees.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "File to edit"
            },
            "oldString": {
                "type": "string",
                "description": "Exact text to find and replace"
            },
            "newString": {
                "type": "string",
                "description": "Text to replace oldString with (must differ from oldString)"
            },
            "replaceAll": {
                "type": "boolean",
                "description": "Whether to replace every occurrence of oldString. When false, oldString must match exactly once. Defaults to false."
            }
        },
        "required": ["path", "oldString", "newString"],
        "additionalProperties": false
    })
}

/// Replaces `oldString` in a file with `newString`. Edits that differ only in `\r` apply to the exact bytes; every
/// other edit keeps the file's line endings and byte order mark.
pub fn edit(ctx: &Context<'_>, input: &EditInput) -> Result<ToolOutput, ToolError> {
    if input.old_string == input.new_string {
        return Err(ToolError::new("No changes to apply: oldString and newString are identical."));
    }
    if input.old_string.is_empty() {
        return Err(ToolError::new(
            "oldString must not be empty. Use write to create or overwrite a file.",
        ));
    }
    let path = input.path.as_str();
    let unable = || ToolError::new(format!("Unable to edit {path}"));
    // Taken before the target is resolved, so that the approvals and the change are one locked step.
    let absolute = ctx.workspace.absolute(path)?;
    let _lock = file::lock(&[absolute.as_path()]);
    let target = resolve_file(ctx, path)?;
    // Taken before the read, so a change between the two is caught by the check before the write.
    let entry = file::entry_of(&target.absolute).map_err(|_| unable())?;
    let original = read_editable(&target.absolute, path)?;
    let shown = State { digest: Some(file::digest(&original)), ..entry };
    let source = original.text.as_str();
    let (old, new) = ctx
        .host
        .restore_secrets(source, &input.old_string, &input.new_string)
        .map_err(ToolError::new)?;
    // Strings that differ only in `\r` ask to change the line endings themselves, so they apply to the exact bytes.
    let endings_only = old.replace('\r', "") == new.replace('\r', "");
    let found = if endings_only {
        matching::exact_bytes(source, &old, &new)
    } else {
        matching::find(source, &old, &new)
    };
    let count = found.spans.len();
    let replace_all = input.replace_all == Some(true);
    let replaced =
        (count == 1 || (count > 1 && replace_all)).then(|| found.render(source, replace_all));
    let preview = replaced
        .as_ref()
        .map(|text| diff::file_diff(&target.resource, source, text, Status::Modified));
    authorize_edit(ctx, &target, preview.as_ref())?;
    if count == 0 {
        return Err(miss(ctx, &target.resource, path, source, &old, &new));
    }
    if count > 1 && !replace_all {
        return Err(ToolError::new(format!(
            "Found {count} matches for oldString, but expected exactly one. Add more surrounding context to make oldString unique, or set replaceAll to true to replace every occurrence."
        )));
    }
    let Some(replaced) = replaced else {
        return Err(unable());
    };
    if replaced == source {
        return Err(ToolError::new(unchanged_message(path, endings_only)));
    }
    file::verify(&target.absolute, &target.resource, &shown)?;
    let committed = commit(ctx.host, &target.absolute, &replaced).map_err(|_| unable())?;
    let formatted = match committed.formatted {
        Some(text) => text,
        None => disk_text(&target.absolute).map_err(|_| unable())?,
    };
    let diff = match preview {
        Some(diff) if formatted == replaced => diff,
        _ => diff::file_diff(&target.resource, source, &formatted, Status::Modified),
    };
    let block = ctx.host.feedback(&target.absolute);
    let plural = if count == 1 { "" } else { "s" };
    Ok(ToolOutput {
        text: format!("Edited {} ({count} replacement{plural}){block}", target.resource),
        files: Vec::new(),
        metadata: json!({ "files": [diff.to_value()] }),
    })
}

/// The error for an oldString that matches nothing. The hint shows file text, so it is given only when the file
/// may be read.
fn miss(
    ctx: &Context<'_>,
    resource: &str,
    path: &str,
    source: &str,
    old: &str,
    new: &str,
) -> ToolError {
    let readable = ctx.permissions.allows(&read_ask(resource));
    let hint = if readable { hint::miss_hint(source, old, new) } else { None };
    let suffix = hint.map(|text| format!("\n\n{text}")).unwrap_or_default();
    ToolError::new(format!(
        "Could not find oldString in {path}. It must match exactly, including whitespace and indentation.{suffix}"
    ))
}

fn unchanged_message(path: &str, endings_only: bool) -> String {
    if endings_only {
        format!("No changes to apply: {path} already has those line endings.")
    } else {
        format!(
            "No changes to apply: the edit leaves {path} unchanged. Line endings follow the file; to change them, write \\r explicitly in oldString or newString."
        )
    }
}

fn read_ask(resource: &str) -> Ask {
    Ask {
        action: "read",
        resources: vec![resource.to_owned()],
        save: vec!["*".to_owned()],
        metadata: None,
    }
}

/// The text of a file that is about to be rewritten. Bytes that are not UTF-8 are refused, since rewriting them
/// would replace them with U+FFFD.
fn read_editable(absolute: &Path, path: &str) -> Result<Text, ToolError> {
    let unable = || ToolError::new(format!("Unable to edit {path}"));
    let meta = match std::fs::metadata(absolute) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(ToolError::new(format!("File not found: {path}")));
        }
        Err(_) => return Err(unable()),
    };
    if meta.is_dir() {
        return Err(ToolError::new(format!("Path is a directory, not a file: {path}")));
    }
    if !meta.is_file() {
        return Err(unable());
    }
    let bytes = std::fs::read(absolute).map_err(|_| unable())?;
    if std::str::from_utf8(&bytes).is_err() {
        return Err(ToolError::new(format!("Unable to edit {path}: {INVALID_UTF8}")));
    }
    Ok(file::decode(&bytes))
}

/// The text of a file as it stands on disk, without its byte order mark.
fn disk_text(absolute: &Path) -> io::Result<String> {
    match file::read_optional_text(absolute)? {
        Some(text) => Ok(text.text),
        None => Err(io::Error::new(io::ErrorKind::NotFound, "file is missing")),
    }
}
