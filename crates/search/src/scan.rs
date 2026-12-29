//! Which files of a project are read. Symbolic links are never followed, nothing outside the project folder is
//! read, and anything the person may not read is left out and reported.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::git_excludes::{GitEnv, read_git_excludes};
use crate::ignore_rules::FolderRules;
use crate::paths::{
    is_gone, is_same_or_ancestor, is_unreadable, normalize_within, posix_extname, sort_utf16,
};

pub use crate::ignore_rules::{IGNORE_FILE_NAMES, SkipListener};

pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const MAX_LISTED_FILES: usize = 50_000;

/// Always skipped, whatever the ignore files say.
const ALWAYS_SKIPPED: [&str; 2] = [".git", "node_modules"];

pub const DEFAULT_EXTENSIONS: &[&str] = &[
    ".c", ".cc", ".cpp", ".cs", ".dart", ".ex", ".exs", ".go", ".h", ".hpp", ".hs", ".java", ".js",
    ".jsx", ".kt", ".lua", ".md", ".mjs", ".cjs", ".php", ".py", ".rb", ".rs", ".scala", ".sh",
    ".swift", ".ts", ".tsx",
];

/// Trims, lowercases, adds the leading dot, then sorts and removes duplicates.
pub fn normalize_extensions<S: AsRef<str>>(list: &[S]) -> Vec<String> {
    let mut normalized: Vec<String> = list
        .iter()
        .map(|ext| crate::paths::js_trim(ext.as_ref()).to_lowercase())
        .map(|ext| if ext.starts_with('.') { ext } else { format!(".{ext}") })
        .filter(|ext| ext != ".")
        .collect();
    sort_utf16(&mut normalized);
    normalized.dedup();
    normalized
}

/// Why this folder is never indexed, or `None`. A file system root, the home folder and the folders above it hold far
/// more than one project, private files included.
pub fn refused_root(root: &Path, home: &Path) -> Result<Option<String>> {
    let resolved = real_path(root)?;
    let holds_home =
        !home.as_os_str().is_empty() && is_same_or_ancestor(&resolved, &real_path(home)?);
    let is_file_system_root = resolved.parent().is_none();
    if !holds_home && !is_file_system_root {
        return Ok(None);
    }
    Ok(Some(format!(
        "Code search does not index {}: it is the filesystem root, your home folder or a folder above it. Open a project folder to use code search.",
        resolved.display()
    )))
}

fn real_path(folder: &Path) -> Result<PathBuf> {
    match fs::canonicalize(folder) {
        Ok(path) => Ok(strip_verbatim(path)),
        Err(source) if is_gone(&source) || is_unreadable(&source) => {
            Ok(std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf()))
        }
        Err(source) => Err(Error::Io { path: folder.to_path_buf(), source }),
    }
}

/// Windows returns `\\?\` paths from `canonicalize`; the plain form is what people see and compare with.
#[cfg(windows)]
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path,
    }
}

#[cfg(not(windows))]
fn strip_verbatim(path: PathBuf) -> PathBuf {
    path
}

fn assert_project_folder(root: &Path, home: &Path) -> Result<()> {
    match refused_root(root, home)? {
        Some(reason) => Err(Error::RefusedRoot(reason)),
        None => Ok(()),
    }
}

/// Decides which relative paths may be listed. Built once per scan from the workspace's rules.
pub struct FileFilter<F: Fn(&str)> {
    home: PathBuf,
    allowed: BTreeSet<String>,
    rules: FolderRules<F>,
}

impl<F: Fn(&str)> FileFilter<F> {
    pub fn allows_directory(&self, rel: &str) -> Result<bool> {
        Ok(!has_skipped_segment(rel) && !self.rules.is_excluded(rel, true)?)
    }

    pub fn allows_file(&self, rel: &str) -> Result<bool> {
        if has_skipped_segment(rel) {
            return Ok(false);
        }
        let extension = posix_extname(rel).to_lowercase();
        if !self.allowed.contains(&extension) {
            return Ok(false);
        }
        Ok(!self.rules.is_excluded(rel, false)?)
    }
}

/// Builds the filter for a project, reading git's rules from the real environment.
/// Refuses the folders `refused_root` names, and an empty extension list.
pub fn create_file_filter<F: Fn(&str)>(
    root: &Path,
    extensions: Option<&[&str]>,
    on_skip: F,
) -> Result<FileFilter<F>> {
    create_file_filter_with_env(root, extensions, &GitEnv::from_process(), on_skip)
}

/// Same as `create_file_filter`, with the environment passed in, so tests and tools never read the real one.
pub fn create_file_filter_with_env<F: Fn(&str)>(
    root: &Path,
    extensions: Option<&[&str]>,
    env: &GitEnv,
    on_skip: F,
) -> Result<FileFilter<F>> {
    assert_project_folder(root, &env.home)?;
    let allowed: BTreeSet<String> = match extensions {
        Some(list) => normalize_extensions(list),
        None => normalize_extensions(DEFAULT_EXTENSIONS),
    }
    .into_iter()
    .collect();
    if allowed.is_empty() {
        return Err(Error::EmptyExtensions);
    }
    let git = read_git_excludes(root, env)?;
    let rules = FolderRules::new(root, git, on_skip)?;
    Ok(FileFilter { home: env.home.clone(), allowed, rules })
}

/// Returns relative, forward-slash file paths in UTF-16 order. Symbolic links are not followed.
pub fn list_files<F: Fn(&str)>(
    root: &Path,
    filter: &FileFilter<F>,
    on_skip: SkipListener<'_>,
) -> Result<Vec<String>> {
    assert_project_folder(root, &filter.home)?;
    let mut found = Vec::new();
    walk(filter, root, "", &mut found, on_skip)?;
    sort_utf16(&mut found);
    Ok(found)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Link,
    Other,
}

fn walk<F: Fn(&str)>(
    filter: &FileFilter<F>,
    root: &Path,
    rel_dir: &str,
    found: &mut Vec<String>,
    on_skip: SkipListener<'_>,
) -> Result<()> {
    for (name, kind) in read_folder(root, rel_dir, on_skip)? {
        if found.len() >= MAX_LISTED_FILES {
            return Ok(());
        }
        let rel = if rel_dir.is_empty() { name } else { format!("{rel_dir}/{name}") };
        if kind == Kind::Directory && filter.allows_directory(&rel)? {
            walk(filter, root, &rel, found, on_skip)?;
        } else if kind == Kind::File && filter.allows_file(&rel)? {
            found.push(rel);
        }
    }
    Ok(())
}

/// A folder below the root may be locked or deleted mid-scan; the root itself failing is a real error.
fn read_folder(
    root: &Path,
    rel_dir: &str,
    on_skip: SkipListener<'_>,
) -> Result<Vec<(String, Kind)>> {
    let dir = if rel_dir.is_empty() { root.to_path_buf() } else { root.join(rel_dir) };
    let listed: io::Result<Vec<(String, Kind)>> = fs::read_dir(&dir)
        .and_then(|iter| iter.map(|entry| entry.and_then(|e| entry_of(&e))).collect());
    match listed {
        Ok(entries) => Ok(entries),
        Err(source) => folder_error(rel_dir, source, on_skip),
    }
}

fn folder_error(
    rel_dir: &str,
    source: io::Error,
    on_skip: SkipListener<'_>,
) -> Result<Vec<(String, Kind)>> {
    if rel_dir.is_empty() || !(is_unreadable(&source) || is_gone(&source)) {
        return Err(Error::Io { path: PathBuf::from(rel_dir), source });
    }
    if is_unreadable(&source) {
        on_skip(rel_dir);
    }
    Ok(Vec::new())
}

fn entry_of(entry: &fs::DirEntry) -> io::Result<(String, Kind)> {
    let file_type = entry.file_type()?;
    let kind = if file_type.is_symlink() {
        Kind::Link
    } else if file_type.is_dir() {
        Kind::Directory
    } else if file_type.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    Ok((entry.file_name().to_string_lossy().into_owned(), kind))
}

fn has_skipped_segment(rel: &str) -> bool {
    rel.split('/').any(|segment| ALWAYS_SKIPPED.contains(&segment))
}

/// Returns the text of a file, or `None` when it is missing, too large, binary or not a regular file.
/// An unreadable one is reported through `on_skip`, since the person can act on it.
pub fn read_indexable(root: &Path, rel: &str, on_skip: SkipListener<'_>) -> Result<Option<String>> {
    let abs = normalize_within(root, rel).ok_or_else(|| Error::EscapesRoot(rel.to_string()))?;
    match read_regular_file(root, rel, &abs) {
        Ok(text) => Ok(text),
        Err(source) if is_unreadable(&source) => {
            on_skip(rel);
            Ok(None)
        }
        Err(source) if is_gone(&source) => Ok(None),
        Err(source) => Err(Error::Io { path: abs, source }),
    }
}

fn read_regular_file(root: &Path, rel: &str, abs: &Path) -> io::Result<Option<String>> {
    // A folder on the way may have become a link since it was listed, which would read from outside the project.
    if has_linked_folder(root, rel)? {
        return Ok(None);
    }
    let info = fs::symlink_metadata(abs)?;
    if !info.is_file() || info.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let bytes = fs::read(abs)?;
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.contains(&0) {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn has_linked_folder(root: &Path, rel: &str) -> io::Result<bool> {
    let parts: Vec<&str> = rel.split('/').collect();
    let folders = &parts[..parts.len().saturating_sub(1)];
    for depth in 1..=folders.len() {
        let folder = root.join(folders[..depth].join("/"));
        if fs::symlink_metadata(&folder)?.file_type().is_symlink() {
            return Ok(true);
        }
    }
    Ok(false)
}
