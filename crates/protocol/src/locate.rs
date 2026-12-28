//! Looks at the disk for what the text alone cannot give: the project root of a job, and the
//! place a path leads to once links are followed.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::Action;
use crate::paths::{NamedPath, ProjectRoot, is_drive_relative};

/// The project root of a job: the nearest folder that holds a `.git` entry, the folder itself
/// included, or the folder when there is no git above it. A git worktree has the `.git` file at
/// its own top, so a job in a worktree gets that worktree as its root.
/// A folder that cannot be read is judged as written: no file under it can then be allowed,
/// because its place on the disk is unknown, and the agent cannot start in it anyway.
pub fn project_root(folder: &Path) -> ProjectRoot {
    let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let root = folder.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(&folder);
    ProjectRoot::new(&text(root), &text(&folder))
}

/// A path the request names, with the place it leads to once links are followed.
pub fn named_path(root: &ProjectRoot, written: &str) -> NamedPath {
    let real = if is_drive_relative(written) {
        None
    } else {
        // Not normalized: `link/../x` must follow the link before the `..` climbs, as the OS does.
        let joined = Path::new(root.folder()).join(written.replace('\\', "/"));
        real_location(&joined).map(|path| text(&path))
    };
    NamedPath { text: written.to_string(), real }
}

/// A target a request names: a file is located on the disk, anything else is only text.
pub fn named_target(root: &ProjectRoot, action: Action, written: &str) -> NamedPath {
    match action {
        Action::Edit | Action::Read => named_path(root, written),
        Action::Command | Action::Network | Action::Tool => NamedPath::text(written),
    }
}

/// The canonical place of `path`. A missing part is added as written, after the longest part
/// that exists is canonicalized. `None` when a part cannot be read, or the path is a dangling link.
fn real_location(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    if std::fs::symlink_metadata(path).is_ok() {
        return None;
    }
    let parent = real_location(path.parent()?)?;
    Some(parent.join(system_name(path.file_name()?)?))
}

/// The name a missing part is written to disk with. On Windows a trailing dot or space is ignored
/// and a `:` starts a stream, so `prod.env. ` and `prod.env::$DATA` are the file `prod.env`, which
/// a deny of `*.env` must match. Unix names are kept as they are.
fn system_name(name: &OsStr) -> Option<OsString> {
    if !cfg!(windows) {
        return Some(name.to_os_string());
    }
    windows_name(name.to_str()?).map(OsString::from)
}

/// The Windows name of `name`: up to a stream mark, without trailing dots and spaces. `None` when
/// nothing is left, since that names no file of its own.
fn windows_name(name: &str) -> Option<&str> {
    let base = name.split(':').next().unwrap_or("").trim_end_matches(['.', ' ']);
    (!base.is_empty()).then_some(base)
}

/// The path as text. Windows writes canonical paths with a `\\?\` prefix, which is dropped so that
/// they compare with the paths the agents write.
fn text(path: &Path) -> String {
    plain_text(&path.to_string_lossy())
}

/// A verbatim path as the plain form the agents write: `\\?\UNC\s\x` becomes `\\s\x`.
fn plain_text(text: &str) -> String {
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_is_the_nearest_folder_with_git_above_the_job() {
        let repo = tempfile::tempdir().expect("a temporary folder");
        std::fs::create_dir(repo.path().join(".git")).expect("a git folder");
        let folder = repo.path().join("sub");
        std::fs::create_dir(&folder).expect("a subfolder");
        let root = project_root(&folder);
        let expected = std::fs::canonicalize(repo.path()).expect("a canonical folder");
        // The root is kept with `/` as separator, as every ProjectRoot is.
        assert_eq!(root.root(), text(&expected).replace('\\', "/"));
        let canonical = std::fs::canonicalize(&folder).expect("canonical");
        assert_eq!(root.folder(), text(&canonical).replace('\\', "/"));
    }

    #[test]
    fn outside_git_the_folder_is_the_root() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let root = project_root(folder.path());
        assert_eq!(root.root(), root.folder());
    }

    #[test]
    fn a_missing_file_is_located_in_its_existing_folder() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let root = project_root(folder.path());
        let named = named_path(&root, "new.txt");
        // The place is written with the system's separator, as the disk writes it.
        let expected =
            text(&std::fs::canonicalize(folder.path()).expect("canonical").join("new.txt"));
        assert_eq!(named.real.as_deref(), Some(expected.as_str()), "root {}", root.folder());
    }

    #[test]
    fn a_missing_name_is_the_file_the_system_opens() {
        assert_eq!(windows_name("prod.env."), Some("prod.env"));
        assert_eq!(windows_name("prod.env. "), Some("prod.env"));
        assert_eq!(windows_name("prod.env::$DATA"), Some("prod.env"));
        assert_eq!(windows_name("new.txt"), Some("new.txt"));
        assert_eq!(windows_name(" . "), None);
        assert_eq!(windows_name(":stream"), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_new_file_with_a_trailing_dot_is_located_as_the_file_it_writes() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let root = project_root(folder.path());
        let named = named_path(&root, "prod.env.");
        assert!(named.real.as_deref().is_some_and(|real| real.ends_with("prod.env")), "{named:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_leads_to_the_place_it_points_at() {
        let project = tempfile::tempdir().expect("a temporary folder");
        let outside = tempfile::tempdir().expect("a temporary folder");
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, "x").expect("a file");
        std::os::unix::fs::symlink(&target, project.path().join("link.txt")).expect("a link");
        let root = project_root(project.path());
        let named = named_path(&root, "link.txt");
        let expected = text(&std::fs::canonicalize(&target).expect("canonical"));
        assert_eq!(named.real.as_deref(), Some(expected.as_str()));
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_has_no_known_place() {
        let project = tempfile::tempdir().expect("a temporary folder");
        std::os::unix::fs::symlink(project.path().join("gone"), project.path().join("link"))
            .expect("a link");
        let root = project_root(project.path());
        assert_eq!(named_path(&root, "link").real, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_dot_dot_after_a_link_climbs_from_the_link_target() {
        use crate::{Action, Effect, Policy, PolicyRule, decide_permission};
        let project = tempfile::tempdir().expect("a temporary folder");
        let outside = tempfile::tempdir().expect("a temporary folder");
        let inner = outside.path().join("inner");
        std::fs::create_dir(&inner).expect("a folder");
        std::os::unix::fs::symlink(&inner, project.path().join("link")).expect("a link");
        let root = project_root(project.path());
        let named = named_path(&root, "link/../passwd");
        let expected =
            text(&std::fs::canonicalize(outside.path()).expect("canonical").join("passwd"));
        assert_eq!(named.real.as_deref(), Some(expected.as_str()));
        let policy = Policy {
            rules: vec![PolicyRule {
                action: Action::Edit,
                pattern: "*".into(),
                effect: Effect::Allow,
            }],
            ..Policy::default()
        };
        let decided = decide_permission(&policy, &root, Action::Edit, &[named]);
        assert_eq!(decided, None);
    }

    #[test]
    fn a_verbatim_windows_path_is_written_as_a_plain_one() {
        assert_eq!(plain_text(r"\\?\C:\w\p"), r"C:\w\p");
        assert_eq!(plain_text(r"\\?\UNC\server\share\x"), r"\\server\share\x");
        assert_eq!(plain_text(r"C:\w"), r"C:\w");
    }

    #[test]
    fn a_drive_relative_name_has_no_known_place() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let root = project_root(folder.path());
        assert_eq!(named_path(&root, "C:x").real, None);
    }
}
