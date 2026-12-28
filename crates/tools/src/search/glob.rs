//! The glob tool: lists the files under a folder whose paths match a pattern, with ripgrep doing the walk.

use super::filter::Visible;
use super::parse;
use super::process::{self, Spec};
use super::render;
use super::scope::{PathType, approve, path_type};
use super::{Failure, bounded, limit_or_default, timed_out};
use crate::host::Context;
use crate::output::{ToolError, ToolOutput};
use crate::workspace::{Kind, authorize_external};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io;
use std::path::Path;

pub const DESCRIPTION: &str =
    "Search file paths using a glob pattern (examples: \"**/*.ts\", \"src/**/*.tsx\").";

/// The input the model sends. `hidden` and `limit` may be left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct GlobInput {
    pub pattern: String,
    pub path: Option<String>,
    pub hidden: Option<bool>,
    pub limit: Option<u64>,
}

/// The JSON schema of the input the model sees.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "description": "Glob pattern to match files against"
            },
            "path": {
                "type": "string",
                "description": "Directory to search. Defaults to the current working directory."
            },
            "hidden": {
                "type": "boolean",
                "description": "Include hidden files and directories (default: false)."
            },
            "limit": {
                "type": "integer",
                "exclusiveMinimum": 0,
                "description": "Maximum number of matching files to return (default: 100)"
            }
        },
        "required": ["pattern"],
        "additionalProperties": false
    })
}

/// Lists the files under the search folder that match the pattern. Protected files are left out.
pub fn glob(ctx: &Context<'_>, ripgrep: &Path, input: &GlobInput) -> Result<ToolOutput, ToolError> {
    let limit = limit_or_default(input.limit)?;
    let search_path = input.path.as_deref().unwrap_or(".");
    let target = ctx
        .workspace
        .resolve(search_path, Some(Kind::Directory), ctx.host)
        .map_err(|_| unable(input))?;
    authorize_external(ctx, &[&target])?;
    approve(ctx, "glob", &input.pattern, metadata(search_path, input))?;
    let root = target.absolute.as_path();
    check_directory(root, search_path, input)?;

    let spec = Spec {
        ripgrep,
        cwd: root,
        args: arguments(&input.pattern, input.hidden.unwrap_or(false)),
        pattern: None,
    };
    let found = bounded(limit, |max| process::run(&spec, max, |line| Ok(Some(parse::path(line)))))
        .map_err(|failure| failure_message(failure, input))?;

    let visible = Visible::new(ctx.host, ctx.workspace, root);
    let paths: Vec<String> = found
        .items
        .iter()
        .filter(|entry| visible.allows(entry))
        .map(|entry| render::display(&root.join(entry)))
        .collect();
    let text = render::glob_text(&paths, found.truncated);
    let metadata = json!({ "count": paths.len(), "truncated": found.truncated });
    Ok(render::output(text, metadata))
}

/// The search path must exist and be a folder. Each refusal has its own message for the model.
fn check_directory(root: &Path, search_path: &str, input: &GlobInput) -> Result<(), ToolError> {
    match path_type(root) {
        Ok(PathType::Directory) => Ok(()),
        Ok(_) => Err(ToolError::new(format!("Search path is not a directory: {search_path}"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(ToolError::new(format!("Search path does not exist: {search_path}")))
        }
        Err(_) => Err(unable(input)),
    }
}

/// The arguments of the ripgrep run. The pattern is in a `--glob=` option, so it can never be read as a flag.
fn arguments(pattern: &str, hidden: bool) -> Vec<String> {
    let mut args = vec!["--no-config".to_owned(), "--files".to_owned()];
    if hidden {
        args.push("--hidden".to_owned());
    }
    args.push(format!("--glob={pattern}"));
    // Positive globs override ripgrep's hidden-file filter, so hidden files are excluded by a negative glob.
    if !hidden {
        args.push("--glob=!**/.*".to_owned());
    }
    args.push("--glob=!**/.git/**".to_owned());
    args.push(".".to_owned());
    args
}

/// What the approval dialog shows: the folder and the options the model gave.
fn metadata(search_path: &str, input: &GlobInput) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("root".to_owned(), Value::String(search_path.to_owned()));
    if let Some(path) = &input.path {
        map.insert("path".to_owned(), Value::String(path.clone()));
    }
    if let Some(hidden) = input.hidden {
        map.insert("hidden".to_owned(), Value::Bool(hidden));
    }
    if let Some(limit) = input.limit {
        map.insert("limit".to_owned(), json!(limit));
    }
    map
}

fn unable(input: &GlobInput) -> ToolError {
    ToolError::new(format!("Unable to find files matching {}", input.pattern))
}

fn failure_message(failure: Failure, input: &GlobInput) -> ToolError {
    match failure {
        Failure::TimedOut => timed_out(),
        Failure::InvalidGlob(message) => {
            ToolError::new(format!("Invalid glob in pattern {message}"))
        }
        Failure::InvalidPattern(_) | Failure::Other => unable(input),
    }
}
