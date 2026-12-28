//! The grep tool: finds lines of text in files, with ripgrep doing the walk and the matching.

use super::filter::Visible;
use super::parse::{self, Row};
use super::process::{self, Spec};
use super::render;
use super::scope::{PathType, approve, path_type};
use super::{Failure, bounded, limit_or_default, timed_out};
use crate::host::Context;
use crate::output::{ToolError, ToolOutput};
use crate::workspace::{Target, authorize_external};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io;
use std::path::{Path, PathBuf};

pub const DESCRIPTION: &str = "Search file contents using ripgrep's regular expression syntax or literal text matching. Use it to locate specific code, symbols, or text patterns, and narrow searches with `path` or `include`. Returns matching file paths, line numbers, and line previews.";

/// The input the model sends. Only `pattern` is required.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrepInput {
    pub pattern: String,
    pub path: Option<String>,
    pub include: Option<String>,
    pub literal: Option<bool>,
    pub case_sensitive: Option<bool>,
    pub limit: Option<u64>,
}

/// The JSON schema of the input the model sees.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "minLength": 1,
                "description": "Regular expression or literal text to match in file contents."
            },
            "path": {
                "type": "string",
                "description": "File or directory to search. Defaults to the current working directory."
            },
            "include": {
                "type": "string",
                "description": "Glob pattern to filter files (for example, \"*.js\" or \"*.{ts,tsx}\")"
            },
            "literal": {
                "type": "boolean",
                "description": "Treat `pattern` as exact text instead of a regular expression (default: false). When true, alternation (`|`) and other regex operators are matched literally; omit `literal` for regex searches."
            },
            "caseSensitive": {
                "type": "boolean",
                "description": "Use case-sensitive matching (default: true)."
            },
            "limit": {
                "type": "integer",
                "exclusiveMinimum": 0,
                "description": "Maximum number of matching lines to return (default: 100)"
            }
        },
        "required": ["pattern"],
        "additionalProperties": false
    })
}

/// Finds the lines that match the pattern under the search path. Protected files are left out.
pub fn grep(ctx: &Context<'_>, ripgrep: &Path, input: &GrepInput) -> Result<ToolOutput, ToolError> {
    if input.pattern.is_empty() {
        return Err(ToolError::new("Pattern must not be empty"));
    }
    let limit = limit_or_default(input.limit)?;
    let search_path = input.path.as_deref().unwrap_or(".");
    let target = ctx.workspace.resolve(search_path, None, ctx.host).map_err(|_| unable(input))?;
    authorize_external(ctx, &[&target])?;
    approve(ctx, "grep", &input.pattern, metadata(input))?;

    let (cwd, file) = search_place(&target, search_path, input)?;
    let spec = Spec {
        ripgrep,
        cwd: &cwd,
        args: arguments(input, file.as_deref()),
        pattern: Some(&input.pattern),
    };
    let found = bounded(limit, |max| process::run(&spec, max, parse::grep_row))
        .map_err(|failure| failure_message(failure, input))?;

    let visible = Visible::new(ctx.host, ctx.workspace, &cwd);
    let matches: Vec<(String, Row)> = found
        .items
        .into_iter()
        .filter(|row| visible.allows(&row.path))
        .map(|row| (render::display(&cwd.join(&row.path)), row))
        .collect();
    let (text, truncated) = render::grep_text(&matches, found.truncated);
    let metadata = json!({ "matches": matches.len(), "truncated": truncated });
    Ok(render::output(text, metadata))
}

/// The folder the search runs in, and the file name when the search path is a single file. A folder is searched
/// itself; a file is searched from its own folder, by its name.
fn search_place(
    target: &Target,
    search_path: &str,
    input: &GrepInput,
) -> Result<(PathBuf, Option<String>), ToolError> {
    let root = target.absolute.as_path();
    let kind = match path_type(root) {
        Ok(kind) => kind,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(ToolError::new(format!("Search path does not exist: {search_path}")));
        }
        Err(_) => return Err(unable(input)),
    };
    if kind == PathType::Directory {
        return Ok((root.to_path_buf(), None));
    }
    let parent = root.parent().ok_or_else(|| unable(input))?.to_path_buf();
    match (kind, root.file_name()) {
        (PathType::File, Some(name)) => Ok((parent, Some(name.to_string_lossy().into_owned()))),
        _ => Ok((parent, None)),
    }
}

/// The arguments of the ripgrep run. The pattern follows `--`, so a pattern that starts with `-` stays a pattern.
fn arguments(input: &GrepInput, file: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "--no-config".to_owned(),
        "--json".to_owned(),
        "--hidden".to_owned(),
        "--no-messages".to_owned(),
    ];
    if input.literal.unwrap_or(false) {
        args.push("--fixed-strings".to_owned());
    }
    if input.case_sensitive == Some(false) {
        args.push("--ignore-case".to_owned());
    }
    if let Some(include) = input.include.as_deref().filter(|glob| !glob.is_empty()) {
        args.push(format!("--glob={include}"));
    }
    args.push("--glob=!**/.git/**".to_owned());
    args.push("--".to_owned());
    args.push(input.pattern.clone());
    args.push(file.unwrap_or(".").to_owned());
    args
}

/// What the approval dialog shows: the root is always the current folder, as in TypeScript.
fn metadata(input: &GrepInput) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("root".to_owned(), Value::String(".".to_owned()));
    if let Some(path) = &input.path {
        map.insert("path".to_owned(), Value::String(path.clone()));
    }
    if let Some(include) = &input.include {
        map.insert("include".to_owned(), Value::String(include.clone()));
    }
    if let Some(literal) = input.literal {
        map.insert("literal".to_owned(), Value::Bool(literal));
    }
    if let Some(case_sensitive) = input.case_sensitive {
        map.insert("caseSensitive".to_owned(), Value::Bool(case_sensitive));
    }
    if let Some(limit) = input.limit {
        map.insert("limit".to_owned(), json!(limit));
    }
    map
}

fn unable(input: &GrepInput) -> ToolError {
    ToolError::new(format!("Unable to grep for {}", input.pattern))
}

fn failure_message(failure: Failure, input: &GrepInput) -> ToolError {
    match failure {
        Failure::TimedOut => timed_out(),
        Failure::InvalidGlob(message) => {
            ToolError::new(format!("Invalid glob in include {message}"))
        }
        Failure::InvalidPattern(message) => {
            ToolError::new(format!("Invalid regex pattern: {message}"))
        }
        Failure::Other => unable(input),
    }
}
