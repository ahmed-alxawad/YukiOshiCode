//! What a missing path tells the model: the file under a look-alike name, the nearest folder that exists,
//! and close names from the folder that should hold the file.

use super::suggest::similar;
use crate::host::{Ask, Context};
use crate::output::ToolError;
use crate::workspace;
use crate::workspace::Target;
use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// The file whose name differs from the requested one only by look-alike characters, when exactly one does.
pub fn alternate_path(absolute: &Path) -> Option<PathBuf> {
    let base = canonical(absolute.file_name()?.to_str()?);
    let folder = absolute.parent()?;
    let mut matches = fs::read_dir(folder).ok()?.filter_map(Result::ok).filter(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && entry.file_name().to_str().is_some_and(|name| canonical(name) == base)
    });
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(folder.join(first.file_name()))
}

/// The text with the characters that look alike made the same: no-break spaces and curly single quotes.
pub fn canonical(name: &str) -> String {
    name.nfc()
        .map(|character| match character {
            '\u{a0}' | '\u{202f}' => ' ',
            '\u{2018}' | '\u{2019}' => '\'',
            other => other,
        })
        .collect()
}

/// The message for a path that does not exist: its folder, the nearest folder that exists, or close names.
pub fn missing(ctx: &Context<'_>, input: &str, requested: &Target) -> ToolError {
    let moved: Vec<String> = reroot(ctx, input, requested).into_iter().collect();
    let Some(folder) = requested.absolute.parent() else {
        return ToolError::new(join_parts(vec![file_not_found(input), did_you_mean(moved)]));
    };
    let parts = match list_names(folder) {
        Listing::Found(names) => {
            let mut suggestions = moved;
            suggestions.extend(
                similar(&names, basename(input))
                    .iter()
                    .map(|entry| join_like_path(&dirname(input), entry)),
            );
            vec![file_not_found(input), did_you_mean(suggestions)]
        }
        Listing::Missing => return missing_folder(input, folder, moved),
        Listing::Unknown => vec![file_not_found(input), did_you_mean(moved)],
    };
    ToolError::new(join_parts(parts))
}

/// A folder that does not exist: names the first missing folder and the nearest one that does.
fn missing_folder(input: &str, folder: &Path, moved: Vec<String>) -> ToolError {
    let mut child = folder.to_path_buf();
    while let Some(parent) = child.parent().map(Path::to_path_buf) {
        match list_names(&parent) {
            Listing::Unknown => break,
            Listing::Found(names) => {
                let base = child
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mut suggestions = moved;
                suggestions.extend(
                    similar(&names, &base)
                        .iter()
                        .map(|entry| parent.join(entry).to_string_lossy().into_owned()),
                );
                let note = format!(
                    "The folder {} does not exist. The nearest folder that does is {}.",
                    child.display(),
                    parent.display()
                );
                return ToolError::new(join_parts(vec![
                    file_not_found(input),
                    note,
                    did_you_mean(suggestions),
                ]));
            }
            Listing::Missing => child = parent,
        }
    }
    ToolError::new(join_parts(vec![file_not_found(input), did_you_mean(moved)]))
}

/// The same file as the model's own root would name it, when the path was written from the parent of the
/// working folder. Only one path is checked, and it must be readable.
fn reroot(ctx: &Context<'_>, input: &str, requested: &Target) -> Option<String> {
    let root = ctx.workspace.cwd.as_path();
    let above = root.parent()?;
    let absolute = requested.absolute.as_path();
    if workspace::contains(root, absolute) || !workspace::contains(above, absolute) {
        return None;
    }
    let candidate = root.join(workspace::relative(above, absolute));
    let target = ctx.workspace.resolve(&candidate.to_string_lossy(), None, ctx.host).ok()?;
    if fs::metadata(&target.absolute).is_err() {
        return None;
    }
    let readable = ctx.permissions.allows(&Ask {
        action: "read",
        resources: vec![target.resource.clone()],
        save: vec!["*".to_owned()],
        metadata: None,
    });
    if !readable {
        return None;
    }
    let as_written = Path::new(input).is_absolute() || input.starts_with("~/");
    Some(if as_written { target.absolute.to_string_lossy().into_owned() } else { target.resource })
}

enum Listing {
    Found(Vec<String>),
    /// The folder does not exist, or a folder above it is missing.
    Missing,
    /// The folder cannot be listed for another reason, such as being a file.
    Unknown,
}

fn list_names(folder: &Path) -> Listing {
    match fs::metadata(folder) {
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Listing::Missing
        }
        Err(_) => Listing::Unknown,
        Ok(meta) if !meta.is_dir() => Listing::Unknown,
        Ok(_) => match fs::read_dir(folder) {
            Ok(entries) => Listing::Found(
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect(),
            ),
            Err(_) => Listing::Unknown,
        },
    }
}

fn file_not_found(input: &str) -> String {
    format!("File not found: {input}")
}

/// The "Did you mean" block with at most three names, or nothing when there are none.
fn did_you_mean(suggestions: Vec<String>) -> String {
    if suggestions.is_empty() {
        return String::new();
    }
    let shown: Vec<String> = suggestions.into_iter().take(3).collect();
    format!("Did you mean one of these?\n{}", shown.join("\n"))
}

/// Joins the blocks of a message with blank lines, leaving out the empty ones.
fn join_parts(parts: Vec<String>) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n")
}

fn is_separator(character: char) -> bool {
    character == '/' || (cfg!(windows) && character == '\\')
}

/// The folder part of a typed path, as `path.dirname` gives it.
pub fn dirname(input: &str) -> String {
    let trimmed = input.trim_end_matches(is_separator);
    if trimmed.is_empty() {
        return if input.is_empty() { ".".to_owned() } else { MAIN_SEPARATOR.to_string() };
    }
    match trimmed.rfind(is_separator) {
        None => ".".to_owned(),
        Some(0) => trimmed[..1].to_owned(),
        Some(index) => trimmed[..index].to_owned(),
    }
}

/// The last part of a typed path, as `path.basename` gives it.
pub fn basename(input: &str) -> &str {
    let trimmed = input.trim_end_matches(is_separator);
    match trimmed.rfind(is_separator) {
        Some(index) => &trimmed[index + 1..],
        None => trimmed,
    }
}

/// Joins a folder and a name the way `path.join` does for a relative folder such as `.`.
pub fn join_like_path(folder: &str, name: &str) -> String {
    if folder == "." || folder.is_empty() {
        name.to_owned()
    } else if folder.ends_with(is_separator) {
        format!("{folder}{name}")
    } else {
        format!("{folder}{MAIN_SEPARATOR}{name}")
    }
}
