//! Replaces a file in one step. The new content goes to a `.tmp` file beside it, is synced, and is
//! renamed over the old file. A crash leaves the old file or the new one, never a mix.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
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
    rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        sys::sync_dir(dir)?;
    }
    Ok(())
}

/// Renames `from` over `to`, and waits for a file that is busy to be free. On Windows the rename
/// fails while another program has the old file open without sharing deletes (a virus scan or an
/// indexer, for example); a failed rename would make the save fail, and a save that fails stops a
/// message from going out. So the rename is tried again, with pauses of 10, 20, 40 and 80 milliseconds.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    rename_with(from, to, |from, to| fs::rename(from, to), thread::sleep)
}

const RENAME_TRIES: u32 = 5;
const FIRST_PAUSE: Duration = Duration::from_millis(10);

/// The rename and the pause are passed in, so that the retries can be tested on any system.
fn rename_with(
    from: &Path,
    to: &Path,
    mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
    mut pause: impl FnMut(Duration),
) -> io::Result<()> {
    let mut pause_for = FIRST_PAUSE;
    for _ in 1..RENAME_TRIES {
        match rename(from, to) {
            Err(error) if is_busy(&error) => {
                pause(pause_for);
                pause_for *= 2;
            }
            other => return other,
        }
    }
    rename(from, to)
}

/// A file that another program holds open: access denied, or on Windows the sharing and lock
/// violations (32 and 33). Any other failure is final at once.
fn is_busy(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)))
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
    fn a_busy_file_is_renamed_after_a_retry() {
        let (from, to) = (Path::new("new.tmp"), Path::new("record.json"));
        let mut tries = 0;
        let mut pauses = Vec::new();

        let result = rename_with(
            from,
            to,
            |_, _| {
                tries += 1;
                if tries < 3 {
                    Err(io::Error::from(io::ErrorKind::PermissionDenied))
                } else {
                    Ok(())
                }
            },
            |pause| pauses.push(pause),
        );

        assert!(result.is_ok());
        assert_eq!(tries, 3);
        assert_eq!(pauses, [FIRST_PAUSE, FIRST_PAUSE * 2]);
    }

    #[test]
    fn a_file_that_stays_busy_fails_after_the_last_try() {
        let mut tries = 0;

        let result = rename_with(
            Path::new("new.tmp"),
            Path::new("record.json"),
            |_, _| {
                tries += 1;
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            },
            |_| {},
        );

        assert!(result.is_err());
        assert_eq!(tries, RENAME_TRIES);
    }

    #[test]
    fn a_missing_file_is_not_retried() {
        let mut tries = 0;

        let result = rename_with(
            Path::new("new.tmp"),
            Path::new("record.json"),
            |_, _| {
                tries += 1;
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
            |_| panic!("no pause for a failure that is final"),
        );

        assert_eq!(result.expect_err("final").kind(), io::ErrorKind::NotFound);
        assert_eq!(tries, 1);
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
