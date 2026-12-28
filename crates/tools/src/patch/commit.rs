//! Writes the planned changes in order. Each file is checked again before its first change, so that a change
//! made while the patch runs is caught. A failure stops the patch and says which files were already done.

use super::Storage;
use super::plan::{Change, Plan, Shown, entry_state};
use super::preview::patch_file;
use crate::diff::FileDiff;
use crate::file::{self, State};
use crate::host::Host;
use crate::output::{ToolError, ToolOutput};
use crate::workspace::Target;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};

/// Runs every change, formats the files that changed and builds the answer.
pub fn run(host: &dyn Host, storage: &dyn Storage, plan: &Plan) -> Result<ToolOutput, ToolError> {
    let mut writer =
        Writer { storage, shown: &plan.shown, checked: HashSet::new(), completed: Vec::new() };
    for change in &plan.changes {
        writer.apply(change)?;
    }
    let formatted = format_entries(host, plan, &writer)?;
    let files: Vec<FileDiff> = plan
        .changes
        .iter()
        .map(|change| match change {
            Change::Delete { .. } => patch_file(change, None),
            _ => patch_file(change, formatted.get(&change.written().absolute).map(String::as_str)),
        })
        .collect();
    let blocks: String = plan
        .entries
        .iter()
        .filter(|entry| entry.content.is_some())
        .map(|entry| host.feedback(&entry.target.absolute))
        .collect();
    let mut lines = vec!["Success. Updated the following files:".to_owned()];
    lines.extend(files.iter().map(|file| format!("{} {}", letter(file), file.file)));
    let text = format!("{}{blocks}", lines.join("\n"));
    let metadata: Value =
        json!({ "files": files.iter().map(FileDiff::to_value).collect::<Vec<_>>() });
    Ok(ToolOutput { text, files: Vec::new(), metadata })
}

fn letter(file: &FileDiff) -> &'static str {
    match file.status {
        crate::diff::Status::Added => "A",
        crate::diff::Status::Deleted => "D",
        crate::diff::Status::Modified => "M",
    }
}

struct Writer<'a> {
    storage: &'a dyn Storage,
    shown: &'a [Shown],
    /// The files already checked before a change, so that a file touched twice is checked once.
    checked: HashSet<PathBuf>,
    /// The resources finished so far, named in a failure message.
    completed: Vec<String>,
}

impl Writer<'_> {
    fn apply(&mut self, change: &Change) -> Result<(), ToolError> {
        match change {
            Change::Delete { target, .. } => {
                self.verify_before(target)?;
                self.storage.remove(&target.absolute).map_err(|error| {
                    self.fail(&format!("Failed to delete {}", target.resource), error)
                })?;
                self.completed.push(target.resource.clone());
            }
            Change::Add { target, content } => {
                self.write_file(target, content, &target.resource)?;
                self.completed.push(target.resource.clone());
            }
            Change::Update { target, moved: None, content, .. } => {
                self.write_file(target, content, &target.resource)?;
                self.completed.push(target.resource.clone());
            }
            Change::Update { target, moved: Some(destination), content, .. } => {
                self.apply_move(target, destination, content)?;
                self.completed.push(destination.resource.clone());
            }
        }
        Ok(())
    }

    /// A move writes the destination and removes the source. A move that only changes case on a system where
    /// both names reach the same file renames in place, so that the removal does not delete the new file.
    fn apply_move(
        &mut self,
        source: &Target,
        destination: &Target,
        content: &str,
    ) -> Result<(), ToolError> {
        if is_recased(source, destination) {
            self.write_file(source, content, &destination.resource)?;
            self.verify_before(destination)?;
            self.storage.rename(&source.absolute, &destination.absolute).map_err(|error| {
                self.fail(&format!("Failed to rename {}", source.resource), error)
            })?;
            return Ok(());
        }
        self.write_file(destination, content, &destination.resource)?;
        self.verify_before(source)?;
        self.storage.remove(&source.absolute).map_err(|error| {
            self.fail(
                &format!("Wrote {} but failed to remove {}", destination.resource, source.resource),
                error,
            )
        })?;
        Ok(())
    }

    /// Checks the file, then writes the content. `resource` names the file in a write failure.
    fn write_file(
        &mut self,
        target: &Target,
        content: &str,
        resource: &str,
    ) -> Result<(), ToolError> {
        self.verify_before(target)?;
        self.storage
            .write(&target.absolute, content.as_bytes())
            .map_err(|error| self.fail(&format!("Failed to write {resource}"), error))
    }

    /// Fails when the file is no longer as the patch was shown it. A file is checked only once.
    fn verify_before(&mut self, target: &Target) -> Result<(), ToolError> {
        let Some(state) = self
            .shown
            .iter()
            .find(|shown| shown.target.absolute == target.absolute)
            .map(|shown| shown.state.clone())
        else {
            return Ok(());
        };
        if !self.checked.insert(target.absolute.clone()) {
            return Ok(());
        }
        verify(&target.absolute, &target.resource, &state).map_err(|error| {
            self.fail(&format!("Stopped before {}", target.resource), error.message)
        })
    }

    /// The message of a failure, with the files that were finished before it.
    fn fail(&self, operation: &str, detail: impl Display) -> ToolError {
        let done = if self.completed.is_empty() {
            String::new()
        } else {
            format!(". Completed before failure: {}", self.completed.join(", "))
        };
        ToolError::new(format!("{operation}: {detail}{done}"))
    }
}

/// Whether a move only changes the case of the name, and both names exist on this system.
fn is_recased(source: &Target, destination: &Target) -> bool {
    let same_name = source.absolute.to_string_lossy().to_lowercase()
        == destination.absolute.to_string_lossy().to_lowercase();
    same_name
        && fs::metadata(&source.absolute).is_ok_and(|meta| meta.is_file())
        && fs::metadata(&destination.absolute).is_ok()
}

/// Formats each file that still has content, and returns the text the formatter left, by path.
fn format_entries(
    host: &dyn Host,
    plan: &Plan,
    writer: &Writer<'_>,
) -> Result<HashMap<PathBuf, String>, ToolError> {
    let mut formatted = HashMap::new();
    for entry in plan.entries.iter().filter(|entry| entry.content.is_some()) {
        let absolute = &entry.target.absolute;
        let current = read_for_format(absolute).map_err(|detail| {
            writer.fail(&format!("Failed to read {}", absolute.display()), detail)
        })?;
        let text = if host.format(absolute) {
            sync_bom(absolute, current.bom).map_err(|error| {
                writer.fail(&format!("Failed to sync {}", absolute.display()), error)
            })?
        } else {
            current.text
        };
        formatted.insert(absolute.clone(), text);
    }
    Ok(formatted)
}

fn read_for_format(absolute: &Path) -> Result<file::Text, String> {
    let bytes = fs::read(absolute).map_err(|error| error.to_string())?;
    Ok(file::decode(&bytes))
}

/// Makes the file keep a byte order mark exactly when `bom` says. Returns the text without the mark.
fn sync_bom(absolute: &Path, bom: bool) -> std::io::Result<String> {
    let bytes = fs::read(absolute)?;
    let decoded = String::from_utf8_lossy(&bytes);
    let (_, text) = file::split_bom(&decoded);
    let canonical = file::join_bom(text, bom);
    if decoded.as_ref() != canonical.as_str() {
        fs::write(absolute, canonical.as_bytes())?;
    }
    Ok(text.to_owned())
}

/// Checks every file before the first write: the question was asked about these states.
pub fn verify_shown(plan: &Plan) -> Result<(), ToolError> {
    for shown in &plan.shown {
        verify(&shown.target.absolute, &shown.target.resource, &shown.state)?;
    }
    Ok(())
}

/// Fails, writing nothing, when the file is no longer in the state it was shown in. This is the check of
/// `file::verify` with the state read by `plan::entry_state`, so that a path below a file counts as missing.
fn verify(absolute: &Path, resource: &str, shown: &State) -> Result<(), ToolError> {
    let unreadable = |_| {
        ToolError::new(format!(
            "The file could not be read again before writing, so nothing was written. Path: {resource}"
        ))
    };
    let mut now = entry_state(absolute).map_err(unreadable)?;
    if shown.digest.is_some()
        && matches!(now.kind, file::EntryKind::File | file::EntryKind::Symlink)
    {
        now.digest =
            file::read_optional_text(absolute).map_err(unreadable)?.as_ref().map(file::digest);
    }
    let same = shown.kind == now.kind
        && shown.link == now.link
        && (shown.digest.is_none() || shown.digest == now.digest);
    if same {
        return Ok(());
    }
    Err(ToolError::new(format!(
        "The file changed while the question was open, read it again. Path: {resource}"
    )))
}
