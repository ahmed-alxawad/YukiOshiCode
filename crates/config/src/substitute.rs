//! `{env:NAME}` and `{file:path}` placeholders in settings text. The values are put in as JSON text, escaped only when a
//! raw value would break the JSON, so existing configs keep their meaning.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::ConfigError;
use crate::jsonc;
use crate::paths::{self, Env};

/// The project a settings file belongs to. Its `{env:}` reads are blanked until the project is trusted, and its
/// `{file:}` reads must resolve, through symlinks, inside the project root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectScope {
    pub root: PathBuf,
    pub trusted: bool,
}

/// Where the text came from. A file's own folder is the base of its relative `{file:}` paths.
#[derive(Debug, Clone, Copy)]
pub enum Origin<'a> {
    File(&'a Path),
    Virtual { source: &'a str, dir: &'a Path },
}

impl Origin<'_> {
    fn dir(&self) -> PathBuf {
        match self {
            Origin::File(path) => path.parent().map(Path::to_path_buf).unwrap_or_default(),
            Origin::Virtual { dir, .. } => dir.to_path_buf(),
        }
    }

    fn source(&self) -> String {
        match self {
            Origin::File(path) => path.display().to_string(),
            Origin::Virtual { source, .. } => (*source).to_string(),
        }
    }
}

/// What `substitute` needs besides the text: the environment to read, the project scope and the home folder for `~/`.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    pub text: &'a str,
    pub origin: Origin<'a>,
    pub env: &'a Env,
    pub project: Option<&'a ProjectScope>,
    pub home: Option<&'a Path>,
}

/// Escapes a string the way JSON.stringify does, without the surrounding quotes.
fn json_escape(value: &str) -> String {
    let quoted = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into());
    quoted[1..quoted.len() - 1].to_string()
}

/// Every `{env:NAME}` placeholder: the name is at least one character and holds no `}`.
fn replace_env(text: &str, env: &Env, escape: bool, project: Option<&ProjectScope>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find("{env:") {
        out.push_str(&rest[..index]);
        let after = &rest[index + 5..];
        match after.find('}') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                let blocked = project.is_some_and(|scope| !scope.trusted);
                let value = if blocked {
                    String::new()
                } else {
                    env.get(name).cloned().unwrap_or_default()
                };
                out.push_str(&if escape { json_escape(&value) } else { value });
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str("{env:");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Applies `{env:VAR}` to JSON settings text. The raw values are used unless they break the JSON.
pub fn substitute_env(text: &str, env: &Env, project: Option<&ProjectScope>) -> String {
    if !text.contains("{env:") {
        return text.to_string();
    }
    let raw = replace_env(text, env, false, project);
    if jsonc::parse(&raw).is_ok() {
        return raw;
    }
    replace_env(text, env, true, project)
}

/// Applies `{env:}` and `{file:}` placeholders to settings text. A missing or unreadable file, or a reference that
/// leaves the project, substitutes an empty string instead of failing the whole file.
pub fn substitute(input: Input<'_>) -> String {
    if !input.text.contains("{file:") {
        return substitute_env(input.text, input.env, input.project);
    }
    let raw = substitute_files(&input, &replace_env(input.text, input.env, false, input.project));
    if !input.text.contains("{env:") || jsonc::parse(&raw).is_ok() {
        return raw;
    }
    substitute_files(&input, &replace_env(input.text, input.env, true, input.project))
}

/// Replaces each `{file:path}` with the trimmed file text. A `{file:}` on a line that starts with `//` is a comment and
/// stays as it is.
fn substitute_files(input: &Input<'_>, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut search = 0;
    while let Some(relative) = text[search..].find("{file:") {
        let start = search + relative;
        let Some(close) = text[start + 6..].find('}').filter(|close| *close > 0) else {
            search = start + 6;
            continue;
        };
        let end = start + 6 + close + 1;
        out.push_str(&text[cursor..start]);
        let token = &text[start..end];
        search = end;
        cursor = end;
        if line_prefix(text, start).trim_start().starts_with("//") {
            out.push_str(token);
            continue;
        }
        let content = file_content(input, &token[6..token.len() - 1]);
        out.push_str(&json_escape(content.trim()));
    }
    out.push_str(&text[cursor..]);
    out
}

fn line_prefix(text: &str, index: usize) -> &str {
    let line_start = text[..index].rfind('\n').map_or(0, |newline| newline + 1);
    &text[line_start..index]
}

/// The text of one referenced file, or an empty string when the reference is refused or cannot be read.
fn file_content(input: &Input<'_>, reference: &str) -> String {
    reference_target(input, reference)
        .and_then(|target| paths::read_text(&target).ok())
        .unwrap_or_default()
}

/// The path a `{file:}` reference reads, or None when the project scope refuses it.
fn reference_target(input: &Input<'_>, reference: &str) -> Option<PathBuf> {
    let expanded = match (reference.strip_prefix("~/"), input.home) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => reference.to_string(),
    };
    let resolved = paths::lexical_resolve(&input.origin.dir(), &expanded);
    match input.project {
        Some(scope) => project_read_path(scope, &resolved),
        None => Some(resolved),
    }
}

/// The files that `{file:}` references name but cannot be read. A refused reference is not missing: it substitutes
/// empty without a problem, as the TypeScript loader does.
pub fn missing_files(input: &Input<'_>) -> Vec<PathBuf> {
    let text = input.text;
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut search = 0;
    while let Some(relative) = text[search..].find("{file:") {
        let start = search + relative;
        let Some(close) = text[start + 6..].find('}').filter(|close| *close > 0) else {
            search = start + 6;
            continue;
        };
        let end = start + 6 + close + 1;
        search = end;
        if line_prefix(text, start).trim_start().starts_with("//") {
            continue;
        }
        let Some(target) = reference_target(input, &text[start + 6..end - 1]) else { continue };
        if paths::read_text(&target).is_err() && !missing.contains(&target) {
            missing.push(target);
        }
    }
    missing
}

/// The real path of a project's file, or None when it lies outside the project root.
fn project_read_path(scope: &ProjectScope, target: &Path) -> Option<PathBuf> {
    let root = paths::real_path(&scope.root);
    let real = paths::real_path(target);
    paths::contains(&root, &real).then_some(real)
}

/// Parses the substituted text, for callers that want the value rather than the text.
pub fn parse_substituted(input: Input<'_>) -> Result<Value, ConfigError> {
    jsonc::parse(&substitute(input))
}

/// The origin's source name, used in warnings so a setting that came out empty can be explained.
pub fn origin_source(origin: &Origin<'_>) -> String {
    origin.source()
}
