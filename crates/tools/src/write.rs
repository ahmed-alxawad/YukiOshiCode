//! The write tool: creates a file or overwrites one, and the steps the edit tool shares with it.

use crate::diff::{self, FileDiff, Status};
use crate::file::{self, State};
use crate::host::{Ask, Context, Host};
use crate::output::{ToolError, ToolOutput};
use crate::workspace::{Kind, Target, authorize_external};
use serde_json::{Value, json};
use std::io;
use std::path::Path;

pub const DESCRIPTION: &str = "Writes a file to the local filesystem, overwriting if one exists.\n\nMissing parent directories are created automatically.\n\nUse this tool to create new files or overwrite existing files. For partial changes, use the edit tool instead.";

/// The JSON schema of the input the model sees.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Path to the file to write to"
            },
            "content": {
                "type": "string",
                "description": "Content to write to the file"
            }
        },
        "required": ["path", "content"],
        "additionalProperties": false
    })
}

/// Creates or overwrites a file. The path is approved before the content is written, and the file must still be
/// as the user was shown it when the write happens.
pub fn write(ctx: &Context<'_>, path: &str, content: &str) -> Result<ToolOutput, ToolError> {
    let target = resolve_file(ctx, path)?;
    let unable = || ToolError::new(format!("Unable to write {path}"));
    let _lock = file::lock(&[target.absolute.as_path()]);
    let entry = file::entry_of(&target.absolute).map_err(|_| unable())?;
    let current = file::read_optional_text(&target.absolute).map_err(|_| unable())?;
    let shown = State { digest: current.as_ref().map(file::digest), ..entry };
    let content = match &current {
        Some(text) => ctx.host.restore_secrets(&text.text, "", content).map_err(ToolError::new)?.1,
        None => content.to_owned(),
    };
    let (_, new_text) = file::split_bom(&content);
    let before = current.as_ref().map_or("", |text| text.text.as_str());
    let status = if current.is_some() { Status::Modified } else { Status::Added };
    let preview = diff::file_diff(&target.resource, before, new_text, status);
    authorize_edit(ctx, &target, Some(&preview))?;
    file::verify(&target.absolute, &target.resource, &shown)?;
    let committed = commit(ctx.host, &target.absolute, &content).map_err(|_| unable())?;
    let verb = if committed.existed { "Wrote" } else { "Created" };
    let block = ctx.host.feedback(&target.absolute);
    Ok(ToolOutput::text(format!("{verb} file successfully: {}{block}", target.resource)))
}

/// Resolves a path to write, refusing protected places and asking for any folder outside the project.
pub(crate) fn resolve_file(ctx: &Context<'_>, path: &str) -> Result<Target, ToolError> {
    let target = ctx.workspace.resolve(path, Some(Kind::File), ctx.host)?;
    refuse_write(ctx, &target)?;
    authorize_external(ctx, &[&target])?;
    Ok(target)
}

/// Fails when the host does not let this file be written at all.
pub(crate) fn refuse_write(ctx: &Context<'_>, target: &Target) -> Result<(), ToolError> {
    match ctx.host.write_refusal(&target.absolute) {
        Some(message) => Err(ToolError::new(message)),
        None => Ok(()),
    }
}

/// Asks for the edit approval of a file, showing the change when it is known.
pub(crate) fn authorize_edit(
    ctx: &Context<'_>,
    target: &Target,
    preview: Option<&FileDiff>,
) -> Result<(), ToolError> {
    refuse_write(ctx, target)?;
    let ask = Ask {
        action: "edit",
        resources: vec![target.resource.clone()],
        save: vec!["*".to_owned()],
        metadata: preview.map(|diff| json!({ "files": [diff.to_value()] })),
    };
    ctx.permissions.assert(&ask)?;
    Ok(())
}

/// What a commit wrote: whether the file existed before, and the text the formatter left, when it ran.
pub(crate) struct Committed {
    pub existed: bool,
    pub formatted: Option<String>,
}

/// Writes text with one byte order mark kept, then runs the formatter. A formatter may change the bytes, so the
/// byte order mark is settled again and the text as it now stands is returned.
pub(crate) fn commit(host: &dyn Host, absolute: &Path, content: &str) -> io::Result<Committed> {
    let written = file::write_text_preserving_bom(absolute, content)?;
    if !host.format(absolute) {
        return Ok(Committed { existed: written.existed, formatted: None });
    }
    let formatted = sync_bom(absolute, written.bom)?;
    Ok(Committed { existed: written.existed, formatted: Some(formatted) })
}

/// Makes the file keep a byte order mark exactly when `bom` says, writing only if that changes the bytes.
fn sync_bom(absolute: &Path, bom: bool) -> io::Result<String> {
    let bytes = std::fs::read(absolute)?;
    let decoded = String::from_utf8_lossy(&bytes);
    let (_, text) = file::split_bom(&decoded);
    let canonical = file::join_bom(text, bom);
    if decoded.as_ref() != canonical.as_str() {
        file::write_bytes(absolute, canonical.as_bytes())?;
    }
    Ok(text.to_owned())
}
