//! The patch tool: adds, deletes, updates and moves files from one patch text.
//!
//! The patch is read in full, every file it names is resolved and approved, and every change is worked out
//! before anything is written. A file that changes while the question is open, or a write that fails, stops the
//! patch; the answer then names the files that were already done.

mod apply;
mod commit;
mod js;
mod parse;
mod plan;
mod preview;

use crate::file;
use crate::host::Context;
use crate::output::{ToolError, ToolOutput};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};

pub const DESCRIPTION: &str = include_str!("description.txt");
pub const GRAMMAR: &str = include_str!("grammar.txt");

/// The JSON schema of the input the model sees.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "patchText": {
                "type": "string",
                "description": "The full patch text describing add, update, and delete operations"
            }
        },
        "required": ["patchText"],
        "additionalProperties": false
    })
}

/// The writes a patch makes. The program uses [`Disk`]; a test may put its own in place to make a write fail.
pub trait Storage {
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    fn remove(&self, path: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
}

/// The real file system. Missing parent folders are created for a write.
pub struct Disk;

impl Storage for Disk {
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if path.is_dir() {
            let message =
                format!("EISDIR: illegal operation on a directory, open '{}'", path.display());
            return Err(io::Error::new(io::ErrorKind::IsADirectory, message));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, bytes)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
}

/// Applies a patch to the files it names.
pub fn patch(ctx: &Context<'_>, patch_text: &str) -> Result<ToolOutput, ToolError> {
    patch_with(ctx, patch_text, &Disk)
}

/// Applies a patch, writing through `storage`.
pub fn patch_with(
    ctx: &Context<'_>,
    patch_text: &str,
    storage: &dyn Storage,
) -> Result<ToolOutput, ToolError> {
    if patch_text.is_empty() {
        return Err(ToolError::new("patchText is required"));
    }
    let hunks = parse::parse(patch_text)
        .map_err(|error| ToolError::new(format!("patch verification failed: {error}")))?;
    if hunks.is_empty() {
        return Err(ToolError::new("patch rejected: empty patch"));
    }
    let locked = lock_paths(ctx, &hunks)?;
    let refs: Vec<&Path> = locked.iter().map(PathBuf::as_path).collect();
    let _lock = file::lock(&refs);
    let plan = plan::prepare(ctx, &hunks)?;
    plan::ask_edit(ctx, &plan)?;
    commit::verify_shown(&plan)?;
    commit::run(ctx.host, storage, &plan)
}

/// Every path the patch names, as absolute paths, so that other tools wait for this patch.
fn lock_paths(ctx: &Context<'_>, hunks: &[parse::Hunk]) -> Result<Vec<PathBuf>, ToolError> {
    let mut paths = Vec::new();
    for hunk in hunks {
        paths.push(ctx.workspace.absolute(hunk.path())?);
        if let parse::Hunk::Update { move_path: Some(destination), .. } = hunk {
            paths.push(ctx.workspace.absolute(destination)?);
        }
    }
    Ok(paths)
}
