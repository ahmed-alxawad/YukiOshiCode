//! The steps the two search tools share before ripgrep runs: what kind of place the search path is, and the
//! approval for the search itself.

use crate::host::{Ask, Context};
use crate::output::ToolError;
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::Path;

/// What the search path is. A link counts as what it points to, as the search follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathType {
    File,
    Directory,
    Other,
}

/// The kind of the path, or `NotFound` when nothing is there.
pub(crate) fn path_type(absolute: &Path) -> io::Result<PathType> {
    let metadata = fs::metadata(absolute)?;
    Ok(if metadata.is_dir() {
        PathType::Directory
    } else if metadata.is_file() {
        PathType::File
    } else {
        PathType::Other
    })
}

/// Asks for the search approval, with the metadata the user sees. The pattern is the resource, as in TypeScript.
pub(crate) fn approve(
    ctx: &Context<'_>,
    action: &'static str,
    pattern: &str,
    metadata: Map<String, Value>,
) -> Result<(), ToolError> {
    ctx.permissions.assert(&Ask {
        action,
        resources: vec![pattern.to_owned()],
        save: vec!["*".to_owned()],
        metadata: Some(Value::Object(metadata)),
    })?;
    Ok(())
}
