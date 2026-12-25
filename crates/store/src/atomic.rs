//! Replaces a file in one step. The new content goes to a `.tmp` file beside it, is synced, and is
//! renamed over the old file. A crash leaves the old file or the new one, never a mix.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::sys;

pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_with(path, |file| file.write_all(bytes))
}

/// Writes the new content with `write`. When `write` fails, the old file stays and the `.tmp`
/// file is left for the next start to remove.
pub fn replace_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let tmp = temp_path(path);
    let mut file = sys::private_options().write(true).create(true).truncate(true).open(&tmp)?;
    write(&mut file)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        sys::sync_dir(dir)?;
    }
    Ok(())
}

pub fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn interrupted_rewrite_keeps_the_old_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("record.json");
        fs::write(&path, b"old").expect("old file");

        let result = replace_with(&path, |file| {
            file.write_all(b"new and only ha")?;
            Err(io::Error::other("power cut"))
        });

        assert!(result.is_err());
        assert_eq!(fs::read(&path).expect("old file kept"), b"old");
        assert_eq!(fs::read(temp_path(&path)).expect("partial file"), b"new and only ha");
    }

    #[test]
    fn replace_swaps_in_the_new_content() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("record.json");
        fs::write(&path, b"old").expect("old file");

        replace(&path, b"new").expect("replace");

        assert_eq!(fs::read(&path).expect("new file"), b"new");
        assert!(!temp_path(&path).exists());
    }
}
