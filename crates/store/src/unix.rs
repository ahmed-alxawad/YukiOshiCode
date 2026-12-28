//! Unix: files and folders belong to the user only (0600 and 0700), and folders can be synced.

use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

/// Options for private files. A link is refused, so no file outside the store is opened.
pub fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    options
}

/// Creates the folder with mode 0700 when it is missing. Its parent must exist.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// Makes a folder that exists already private to the user. A link is refused: its target is not
/// the store's to change.
pub fn restrict_dir(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other(format!(
            "{} must be a folder of its own, not a link or a file",
            path.display()
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

/// Makes renames inside the folder durable.
pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn restricting_a_link_leaves_its_target_alone() {
        let root = tempfile::tempdir().expect("a folder");
        let target = root.path().join("shared");
        fs::create_dir(&target).expect("a folder");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).expect("a mode");
        let link = root.path().join("agents");
        symlink(&target, &link).expect("a link");

        assert!(restrict_dir(&link).is_err(), "a link is refused");
        let mode = fs::metadata(&target).expect("the target").permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "the target keeps its mode");
    }

    #[test]
    fn private_files_are_not_opened_through_a_link() {
        let root = tempfile::tempdir().expect("a folder");
        let target = root.path().join("elsewhere");
        fs::write(&target, "keep").expect("a file");
        let link = root.path().join("record.json");
        symlink(&target, &link).expect("a link");

        let opened = private_options().write(true).truncate(true).open(&link);
        assert!(opened.is_err(), "a link is refused");
        assert_eq!(fs::read_to_string(&target).expect("the target"), "keep");
    }
}
