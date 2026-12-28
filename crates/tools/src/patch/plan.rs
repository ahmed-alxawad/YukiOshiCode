//! Works out every change of a patch before anything is written: each target resolved and approved for its
//! folder, each file read, and each update derived. Later hunks see the text that earlier hunks leave behind.

use super::apply;
use super::parse::{Chunk, Hunk};
use crate::file::{self, INVALID_UTF8, State, Text};
use crate::host::{Ask, Context};
use crate::output::ToolError;
use crate::workspace::{Kind, Target};
use serde_json::json;
use std::fs;
use std::io;
use std::path::Path;
use std::rc::Rc;

/// One file change, in the order the hunks give.
#[derive(Debug, Clone)]
pub enum Change {
    Add { target: Target, content: Rc<str> },
    Delete { target: Target, before: String },
    Update { target: Target, moved: Option<Target>, content: Rc<str>, before: String },
}

impl Change {
    pub fn target(&self) -> &Target {
        match self {
            Change::Add { target, .. }
            | Change::Delete { target, .. }
            | Change::Update { target, .. } => target,
        }
    }

    /// The destination of a move that really changes the path.
    pub fn moved(&self) -> Option<&Target> {
        match self {
            Change::Update { moved, .. } => moved.as_ref(),
            _ => None,
        }
    }

    /// The path the change ends at: the destination of a move, otherwise the target itself.
    pub fn written(&self) -> &Target {
        self.moved().unwrap_or_else(|| self.target())
    }

    pub fn before(&self) -> &str {
        match self {
            Change::Add { .. } => "",
            Change::Delete { before, .. } | Change::Update { before, .. } => before,
        }
    }

    /// The text the file has after the change, without its byte order mark, before any formatter ran.
    pub fn after(&self) -> &str {
        match self {
            Change::Add { content, .. } | Change::Update { content, .. } => {
                file::split_bom(content).1
            }
            Change::Delete { .. } => "",
        }
    }

    pub fn status(&self) -> crate::diff::Status {
        match self {
            Change::Add { .. } => crate::diff::Status::Added,
            Change::Delete { .. } => crate::diff::Status::Deleted,
            Change::Update { .. } => crate::diff::Status::Modified,
        }
    }
}

/// What a file looked like before the first change, checked again before its first write.
#[derive(Debug, Clone)]
pub struct Shown {
    pub target: Target,
    pub state: State,
}

/// The content a file must end with: `Some` to write, `None` when it is removed.
#[derive(Debug, Clone)]
pub struct Entry {
    pub target: Target,
    pub content: Option<Rc<str>>,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub shown: Vec<Shown>,
    pub entries: Vec<Entry>,
}

/// Plans every hunk. Nothing is written, and a file's own check is kept for the write.
pub fn prepare(ctx: &Context<'_>, hunks: &[Hunk]) -> Result<Plan, ToolError> {
    let mut plan = Plan::default();
    for hunk in hunks {
        prepare_hunk(ctx, &mut plan, hunk)?;
    }
    Ok(plan)
}

fn prepare_hunk(ctx: &Context<'_>, plan: &mut Plan, hunk: &Hunk) -> Result<(), ToolError> {
    let target = resolve_target(ctx, hunk.path())?;
    plan.remember(&target, hunk.path())?;
    match hunk {
        Hunk::Add { contents, .. } => {
            let content: Rc<str> = Rc::from(contents.as_str());
            plan.entries_set(target.clone(), Some(content.clone()));
            plan.changes.push(Change::Add { target, content });
            Ok(())
        }
        Hunk::Delete { .. } => prepare_delete(plan, target),
        Hunk::Update { path, move_path, chunks } => {
            prepare_update(ctx, plan, target, path, move_path.as_deref(), chunks)
        }
    }
}

fn prepare_delete(plan: &mut Plan, target: Target) -> Result<(), ToolError> {
    let previous = plan.entry_content(&target.absolute);
    if matches!(previous, Some(None)) {
        return Err(verification(format!(
            "Failed to delete {}: file does not exist",
            target.resource
        )));
    }
    let read = match previous {
        Some(_) => None,
        None => {
            let text = read_text(&target.absolute).map_err(|message| {
                verification(format!("Failed to delete {}: {message}", target.resource))
            })?;
            plan.remember_text(&target, &text);
            Some(text)
        }
    };
    let before = match (previous, read) {
        (Some(Some(content)), _) => file::split_bom(&content).1.to_owned(),
        (_, Some(text)) => text.text,
        _ => String::new(),
    };
    plan.entries_set(target.clone(), None);
    plan.changes.push(Change::Delete { target, before });
    Ok(())
}

fn prepare_update(
    ctx: &Context<'_>,
    plan: &mut Plan,
    target: Target,
    path: &str,
    move_path: Option<&str>,
    chunks: &[Chunk],
) -> Result<(), ToolError> {
    let previous = plan.entry_content(&target.absolute);
    if matches!(previous, Some(None)) {
        return Err(verification(format!(
            "Failed to read file to update {}: file does not exist",
            target.absolute.display()
        )));
    }
    let original = match previous {
        Some(Some(content)) => content,
        _ => {
            let text = read_editable(&target.absolute).map_err(|message| {
                verification(format!(
                    "Failed to read file to update {}: {message}",
                    target.absolute.display()
                ))
            })?;
            plan.remember_text(&target, &text);
            Rc::from(file::join_bom(&text.text, text.bom))
        }
    };
    let before = file::split_bom(&original).1.to_owned();
    let derived = apply::derive(path, chunks, &original).map_err(verification)?;
    let moved = match move_path {
        Some(destination) => {
            let destination = resolve_target(ctx, destination)?;
            plan.remember(&destination, path)?;
            Some(destination).filter(|destination| destination.absolute != target.absolute)
        }
        None => None,
    };
    let content: Rc<str> = Rc::from(file::join_bom(&derived.content, derived.bom));
    match &moved {
        Some(destination) => {
            plan.entries_set(target.clone(), None);
            plan.entries_set(destination.clone(), Some(content.clone()));
        }
        None => plan.entries_set(target.clone(), Some(content.clone())),
    }
    plan.changes.push(Change::Update { target, moved, content, before });
    Ok(())
}

fn verification(message: String) -> ToolError {
    ToolError::new(format!("patch verification failed: {message}"))
}

/// Resolves a path the patch names. A path outside the project is approved on its own, with the file and the
/// folder it lies in, before anything is read from it.
fn resolve_target(ctx: &Context<'_>, path: &str) -> Result<Target, ToolError> {
    let target = ctx.workspace.resolve(path, Some(Kind::File), ctx.host)?;
    crate::write::refuse_write(ctx, &target)?;
    if let Some(external) = &target.external {
        ctx.permissions.assert(&Ask {
            action: "external_directory",
            resources: vec![external.resource.clone()],
            save: vec![external.save.clone()],
            metadata: Some(json!({
                "filepath": target.absolute.display().to_string(),
                "parentDir": external.directory.display().to_string(),
            })),
        })?;
    }
    Ok(target)
}

impl Plan {
    /// Records how a file looks before the patch first touches it. A file that cannot be inspected is an error
    /// for the hunk that names it.
    fn remember(&mut self, target: &Target, hunk_path: &str) -> Result<(), ToolError> {
        if self.shown.iter().any(|shown| shown.target.absolute == target.absolute) {
            return Ok(());
        }
        let state = entry_state(&target.absolute)
            .map_err(|_| ToolError::new(format!("Unable to prepare patch at {hunk_path}")))?;
        self.shown.push(Shown { target: target.clone(), state });
        Ok(())
    }

    fn remember_text(&mut self, target: &Target, text: &Text) {
        if let Some(shown) =
            self.shown.iter_mut().find(|shown| shown.target.absolute == target.absolute)
        {
            shown.state.digest = Some(file::digest(text));
        }
    }

    /// The content a file has according to the hunks so far: `None` when nothing has touched it, `Some(None)`
    /// when a hunk removes it, and `Some(Some(text))` when a hunk leaves this text.
    fn entry_content(&self, absolute: &Path) -> Option<Option<Rc<str>>> {
        self.entries
            .iter()
            .find(|entry| entry.target.absolute == absolute)
            .map(|entry| entry.content.clone())
    }

    fn entries_set(&mut self, target: Target, content: Option<Rc<str>>) {
        match self.entries.iter_mut().find(|entry| entry.target.absolute == target.absolute) {
            Some(entry) => entry.content = content,
            None => self.entries.push(Entry { target, content }),
        }
    }
}

/// The state of a path as the check before a write sees it. A path below a file is missing, as TypeScript's
/// stat reports it, rather than an error.
pub fn entry_state(absolute: &Path) -> io::Result<State> {
    match file::entry_of(absolute) {
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
            Ok(State { kind: file::EntryKind::Missing, link: None, digest: None })
        }
        other => other,
    }
}

/// The text of a file as the tool reads it for a change: the bytes are decoded, with bad bytes replaced.
fn read_text(absolute: &Path) -> Result<Text, String> {
    read_bytes(absolute).map(|bytes| file::decode(&bytes))
}

/// The text of a file that will be rewritten. A file that is not valid UTF-8 is refused.
fn read_editable(absolute: &Path) -> Result<Text, String> {
    let bytes = read_bytes(absolute)?;
    if std::str::from_utf8(&bytes).is_err() {
        return Err(INVALID_UTF8.to_owned());
    }
    Ok(file::decode(&bytes))
}

fn read_bytes(absolute: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::metadata(absolute).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "file does not exist".to_owned(),
        _ => error.to_string(),
    })?;
    if meta.is_dir() {
        return Err("path is a directory".to_owned());
    }
    // A pipe or device could block the read for ever, so only regular files are read.
    if !meta.is_file() {
        return Err("not a regular file".to_owned());
    }
    fs::read(absolute).map_err(|error| error.to_string())
}

/// Asks once for the edit approval of every file the patch changes, with the change of each.
pub fn ask_edit(ctx: &Context<'_>, plan: &Plan) -> Result<(), ToolError> {
    let mut targets: Vec<&crate::workspace::Target> = Vec::new();
    for change in &plan.changes {
        targets.push(change.target());
        if let Some(destination) = change.moved() {
            targets.push(destination);
        }
    }
    let mut resources: Vec<String> = Vec::new();
    for target in &targets {
        if !resources.contains(&target.resource) {
            resources.push(target.resource.clone());
        }
    }
    let files: Vec<crate::diff::FileDiff> =
        plan.changes.iter().map(|change| super::preview::patch_file(change, None)).collect();
    let diff: String = files.iter().map(|file| format!("{}\n", file.patch)).collect();
    let filepath =
        targets.iter().map(|target| target.resource.as_str()).collect::<Vec<_>>().join(", ");
    ctx.permissions.assert(&Ask {
        action: "edit",
        resources,
        save: vec!["*".to_owned()],
        metadata: Some(json!({
            "filepath": filepath,
            "diff": diff,
            "files": files.iter().map(crate::diff::FileDiff::to_value).collect::<Vec<_>>(),
        })),
    })?;
    Ok(())
}
