//! Path and string helpers that behave the way the TypeScript code search does.
//! Matching JavaScript here is what keeps the two versions in step.

use std::cmp::Ordering;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The extension of the last segment of a forward-slash path, as Node's `path.posix.extname` gives it.
/// Leading dots do not start an extension (".gitignore" has none), but a name such as "a." has the extension ".".
pub fn posix_extname(rel_path: &str) -> &str {
    let name = rel_path.rsplit('/').next().unwrap_or("");
    let Some(dot) = name.rfind('.') else {
        return "";
    };
    let left = &name[..dot];
    if left.is_empty() {
        return "";
    }
    let only_dots_before = left.chars().all(|c| c == '.');
    // Node returns "" for the names ".." and "..." style of a dot with no name before it.
    if only_dots_before && dot == 1 && dot + 1 == name.len() {
        return "";
    }
    &name[dot..]
}

/// Whitespace as JavaScript's `String.prototype.trim` sees it: the Unicode space separators
/// plus the byte order mark, but not U+0085, which Rust counts as whitespace.
pub fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// Trims the ends the way JavaScript's `trim` does.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// True when the text is empty after JavaScript-style trimming.
pub fn is_js_blank(text: &str) -> bool {
    text.chars().all(is_js_space)
}

/// The `\s` class of JavaScript, written out for the regex crate so both sides agree.
pub const JS_SPACE: &str = r"[\t\n\x0B\f\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";

/// Strings sorted by UTF-16 code units, which is what JavaScript's default `sort` uses.
pub fn sort_utf16(items: &mut [String]) {
    items.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

/// The path with `.` and `..` removed without touching the disk, the way `path.resolve` does for relative input.
/// Returns an error when a `..` would climb above the start, so a caller can refuse the path.
pub fn normalize_within(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut parts: Vec<&str> = Vec::new();
    for component in Path::new(rel).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let mut out = base.to_path_buf();
    for part in parts {
        out.push(part);
    }
    Some(out)
}

/// Resolves a path from configuration against the folder that holds the file that names it.
pub fn resolve_from(base: &Path, value: &str) -> PathBuf {
    let candidate = Path::new(value);
    if candidate.is_absolute() { candidate.to_path_buf() } else { base.join(candidate) }
}

/// `ENOENT`, `ENOTDIR` and `EISDIR`: the path is not there (any more), so it has no content to read.
pub fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::IsADirectory
    )
}

/// `EACCES` and `EPERM`: the person may not read it, so it is reported rather than treated as empty.
pub fn is_unreadable(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// Missing now, although it was listed a moment ago: a folder can be removed mid-scan.
pub fn is_gone(error: &io::Error) -> bool {
    is_missing(error) || error.raw_os_error().is_some_and(is_loop_code)
}

#[cfg(target_os = "linux")]
fn is_loop_code(code: i32) -> bool {
    code == 40
}

#[cfg(target_os = "macos")]
fn is_loop_code(code: i32) -> bool {
    code == 62
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn is_loop_code(_code: i32) -> bool {
    false
}

/// Compares two paths for the same location. Windows file names ignore case, so its comparison does too.
pub fn same_component(a: &Component<'_>, b: &Component<'_>) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    } else {
        a == b
    }
}

/// True when `ancestor` is `path` itself or one of its parents, compared by whole components.
pub fn is_same_or_ancestor(ancestor: &Path, path: &Path) -> bool {
    let mut left = ancestor.components();
    let mut right = path.components();
    loop {
        match (left.next(), right.next()) {
            (None, _) => return true,
            (Some(a), Some(b)) if same_component(&a, &b) => {}
            _ => return false,
        }
    }
}

pub fn compare_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
