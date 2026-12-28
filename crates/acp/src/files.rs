//! Paths the agent names, checked against the working folder. Links count: a link that leads
//! outside the folder is outside.

use std::path::{Component, Path, PathBuf};

/// Whether `path` (absolute, or relative to `root`) lies inside `root`. `root` must be canonical.
/// A path that does not exist yet is judged by its folder.
pub fn inside(root: &Path, path: &Path) -> bool {
    let absolute = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
    resolve(&absolute).is_some_and(|resolved| resolved.starts_with(root))
}

/// The real location of `path`, with every link followed. `None` when it cannot be decided.
fn resolve(path: &Path) -> Option<PathBuf> {
    if path.components().any(|part| matches!(part, Component::ParentDir)) && !path.exists() {
        return None;
    }
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    // Not there (yet), or a link whose target is missing. A dangling link is refused.
    let meta = std::fs::symlink_metadata(path).ok();
    if meta.is_some_and(|meta| meta.file_type().is_symlink()) {
        return None;
    }
    let parent = std::fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;

/// Reads a file only if it lies inside `root` at the moment of reading. The check is made again
/// here, because a link can be swapped while the user is deciding; the file is then read at its
/// real location, not at the name that was checked.
pub async fn read_inside(
    root: &Path,
    path: &Path,
    line: Option<u64>,
    limit: Option<u64>,
) -> Result<String, String> {
    if !inside(root, path) {
        return Err("the policy does not allow reading this path".into());
    }
    let real = std::fs::canonicalize(path).map_err(|err| format!("cannot read the file: {err}"))?;
    if !real.starts_with(root) {
        return Err("the policy does not allow reading this path".into());
    }
    read_text(&real, line, limit).await
}

/// Reads a text file, optionally from a 1-based line, with at most `limit` lines.
pub async fn read_text(
    path: &Path,
    line: Option<u64>,
    limit: Option<u64>,
) -> Result<String, String> {
    let meta =
        tokio::fs::metadata(path).await.map_err(|err| format!("cannot read the file: {err}"))?;
    if meta.len() > MAX_READ_BYTES {
        return Err(format!("the file is larger than {MAX_READ_BYTES} bytes"));
    }
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|err| format!("cannot read the file: {err}"))?;
    let start = line.unwrap_or(1).saturating_sub(1) as usize;
    let count = limit.map_or(usize::MAX, |limit| limit as usize);
    Ok(text.lines().skip(start).take(count).collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_that_leads_out_of_the_folder_is_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let outside = tempfile::tempdir().expect("outside");
        std::fs::write(outside.path().join("secret.txt"), "classified").expect("write");
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), root.join("link.txt"))
            .expect("link");
        let refused = read_inside(&root, Path::new("link.txt"), None, None).await;
        assert!(refused.is_err(), "a link out of the folder must not be read");
    }

    #[test]
    fn files_inside_the_folder_are_inside_including_new_ones() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        std::fs::write(root.join("a.txt"), "x").expect("write");
        assert!(inside(&root, Path::new("a.txt")));
        assert!(inside(&root, &root.join("new.txt")));
        assert!(!inside(&root, Path::new("/")));
        assert!(!inside(&root, &root.join("..").join("escape.txt")));
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_outside() {
        let outer = tempfile::tempdir().expect("tempdir");
        let root_dir = outer.path().join("project");
        std::fs::create_dir(&root_dir).expect("mkdir");
        let root = std::fs::canonicalize(&root_dir).expect("canonical");
        let secret = outer.path().join("secret.txt");
        std::fs::write(&secret, "x").expect("write");
        std::os::unix::fs::symlink(&secret, root.join("link.txt")).expect("link");
        std::os::unix::fs::symlink(outer.path().join("missing.txt"), root.join("dangling.txt"))
            .expect("link");
        std::os::unix::fs::symlink(outer.path(), root.join("folder-link")).expect("link");
        assert!(!inside(&root, &root.join("link.txt")));
        assert!(!inside(&root, &root.join("dangling.txt")));
        assert!(!inside(&root, &root.join("folder-link").join("secret.txt")));
    }

    #[tokio::test]
    async fn reads_a_line_range() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("f.txt");
        std::fs::write(&path, "one\ntwo\nthree\nfour\n").expect("write");
        assert_eq!(read_text(&path, Some(2), Some(2)).await.expect("read"), "two\nthree");
        assert_eq!(read_text(&path, None, None).await.expect("read"), "one\ntwo\nthree\nfour");
        assert!(read_text(&dir.path().join("missing.txt"), None, None).await.is_err());
    }
}
