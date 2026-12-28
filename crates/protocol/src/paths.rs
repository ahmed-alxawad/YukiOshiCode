//! Paths as the permission check reads them. Nothing here touches the disk: `locate` follows the
//! links and the callers pass what it found.

/// The project a job works in, made once when the job starts. Relative paths start from
/// `folder`, and the rules judge paths relative to `root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRoot {
    root: String,
    folder: String,
}

impl ProjectRoot {
    /// Both paths are absolute and free of links.
    pub fn new(root: &str, folder: &str) -> Self {
        Self { root: normalize(root), folder: normalize(folder) }
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }
}

/// One path a request names: as the agent wrote it, and where it leads once links are followed.
/// `real` is `None` when that cannot be told, which a file request never allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedPath {
    pub text: String,
    pub real: Option<String>,
}

impl NamedPath {
    /// A command, host or tool name, which has no place on the disk.
    pub fn text(text: &str) -> Self {
        Self { text: text.to_string(), real: None }
    }

    /// A path judged as if no link stood on the way.
    pub fn without_links(folder: &str, text: &str) -> Self {
        Self { text: text.to_string(), real: Some(absolute_in(folder, text)) }
    }
}

/// Writes `\` as `/`, drops `.` and resolves `..` by the text alone. A `..` above the top stays
/// at the top, and a relative path keeps the `..` it cannot resolve.
pub fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    let (prefix, rest) = split_prefix(&path);
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if prefix.is_empty() => parts.push(".."),
            ".." => {}
            other => parts.push(other),
        }
    }
    format!("{prefix}{}", parts.join("/"))
}

/// The absolute form of `path`: a relative path starts from `folder`.
pub fn absolute_in(folder: &str, path: &str) -> String {
    let path = path.replace('\\', "/");
    if split_prefix(&path).0.is_empty() {
        normalize(&format!("{folder}/{path}"))
    } else {
        normalize(&path)
    }
}

/// The path of `path` below `root`, or `None` when it is not inside `root`. Both are absolute and
/// normalized. A path equal to the root is not inside it.
pub fn relative_to(root: &str, path: &str, ignore_case: bool) -> Option<String> {
    let head = path.get(..root.len())?;
    let same = if ignore_case { head.to_lowercase() == root.to_lowercase() } else { head == root };
    let tail = &path[root.len()..];
    let rest = if root.ends_with('/') { tail } else { tail.strip_prefix('/')? };
    (same && !rest.is_empty()).then(|| rest.to_string())
}

/// A path that names a drive but no folder on it, such as `C:x`. Its place depends on a working
/// folder of that drive that the backend does not know, so it has no known place.
pub fn is_drive_relative(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && !matches!(bytes.get(2), Some(b'/' | b'\\'))
}

/// The prefix that makes a path absolute (`/`, a network share `//`, or a drive such as `C:/`), and
/// the rest of it.
fn split_prefix(path: &str) -> (&str, &str) {
    if let Some(rest) = path.strip_prefix("//") {
        return ("//", rest);
    }
    if let Some(rest) = path.strip_prefix('/') {
        return ("/", rest);
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return (&path[..3], &path[3..]);
    }
    ("", path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_removes_dots_and_resolves_parents_by_text() {
        assert_eq!(normalize("/w/p/./a/../b//c"), "/w/p/b/c");
        assert_eq!(normalize("/../x"), "/x");
        assert_eq!(normalize("C:\\w\\..\\x"), "C:/x");
        assert_eq!(normalize("../x/./y"), "../x/y");
        assert_eq!(normalize("a..b"), "a..b");
    }

    #[test]
    fn a_relative_path_starts_from_the_folder() {
        assert_eq!(absolute_in("/w/p/sub", "a.rs"), "/w/p/sub/a.rs");
        assert_eq!(absolute_in("/w/p/sub", "../x"), "/w/p/x");
        assert_eq!(absolute_in("/w/p/sub", "/etc/hosts"), "/etc/hosts");
        assert_eq!(absolute_in("/w/p", "C:\\x"), "C:/x");
    }

    #[test]
    fn relative_to_needs_the_root_as_a_whole_folder() {
        assert_eq!(relative_to("/w/p", "/w/p/src/a.rs", false), Some("src/a.rs".into()));
        assert_eq!(relative_to("/w/p", "/w/pq/a.rs", false), None);
        assert_eq!(relative_to("/w/p", "/w/p", false), None);
        assert_eq!(relative_to("/", "/etc/x", false), Some("etc/x".into()));
        assert_eq!(relative_to("/w/p", "/W/P/a.rs", false), None);
        assert_eq!(relative_to("/w/p", "/W/P/a.rs", true), Some("a.rs".into()));
        assert_eq!(relative_to("/w/é", "/W/É/a.rs", true), Some("a.rs".into()));
        assert_eq!(relative_to("/w/é", "/W/É/a.rs", false), None);
    }

    #[test]
    fn a_windows_network_path_keeps_its_leading_double_slash() {
        assert_eq!(normalize("\\\\server\\share\\x"), "//server/share/x");
        assert_eq!(normalize("//server/share/../x"), "//server/x");
        assert_eq!(absolute_in("/w/p", "\\\\server\\share\\x"), "//server/share/x");
    }

    #[test]
    fn a_drive_relative_path_is_recognised() {
        assert!(is_drive_relative("C:x"));
        assert!(is_drive_relative("C:"));
        assert!(!is_drive_relative("C:/x"));
        assert!(!is_drive_relative("C:\\x"));
        assert!(!is_drive_relative("x"));
    }
}
