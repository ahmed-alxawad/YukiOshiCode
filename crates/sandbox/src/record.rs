//! The files of the Windows launcher's grant records. They are plain file work, so they are tested on
//! every system. A record is what lets a later launch take back a grant, so it is never left half
//! written, and one that cannot be read is kept aside rather than deleted.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The end of the name of a record that was set aside.
const SET_ASIDE: &str = "bad";

/// Writes `text` as the whole of `path`: a temporary file in the same folder, synced, then renamed
/// over `path`. A full disk or a power loss leaves the old content or the new one, never a part.
pub(crate) fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    let temporary = with_suffix(path, "tmp");
    let written = fs::File::create(&temporary)
        .and_then(|mut file| file.write_all(text.as_bytes()).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        // A full disk leaves part of the file behind.
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Adds one line to `path`, which is made when it is not there. The file is rewritten as a whole, so
/// that a cut-off line cannot be read as another, shorter path. Records are a few lines long.
pub(crate) fn add_line(path: &Path, line: &str) -> io::Result<()> {
    let mut text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    text.push_str(line);
    text.push('\n');
    write_atomically(path, &text)
}

/// Renames a record that cannot be read, so that no later launch stops on it. Returns the new name.
pub(crate) fn set_aside(record: &Path) -> io::Result<PathBuf> {
    let aside = with_suffix(record, SET_ASIDE);
    fs::rename(record, &aside)?;
    Ok(aside)
}

/// Whether the profile `name` has a record, in use or set aside. Such a name is not used again: its
/// SID is made from the name, so a new program would get whatever an old entry still allows.
pub(crate) fn name_is_taken(state: &Path, name: &str) -> bool {
    let record = state.join(format!("{name}.grant"));
    with_suffix(&record, SET_ASIDE).exists() || record.exists()
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_written_and_extended_as_a_whole() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let record = folder.path().join("yk.job.0.grant");
        add_line(&record, "first").expect("made");
        add_line(&record, "second").expect("extended");
        assert_eq!(fs::read_to_string(&record).expect("record"), "first\nsecond\n");
        assert_eq!(
            fs::read_dir(folder.path()).expect("folder").count(),
            1,
            "no temporary file left"
        );
    }

    #[test]
    fn a_write_that_fails_leaves_no_temporary_file() {
        let folder = tempfile::tempdir().expect("temporary folder");
        // A folder in the place of the record makes the rename fail.
        let record = folder.path().join("yk.job.0.grant");
        fs::create_dir(&record).expect("folder");
        assert!(write_atomically(&record, "text\n").is_err());
        assert_eq!(fs::read_dir(folder.path()).expect("folder").count(), 1);
    }

    #[test]
    fn a_record_set_aside_keeps_its_content_and_its_name_stays_taken() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let record = folder.path().join("yk.job.0.grant");
        fs::write(&record, "half").expect("record");
        assert!(name_is_taken(folder.path(), "yk.job.0"));
        let aside = set_aside(&record).expect("set aside");
        assert_eq!(fs::read_to_string(aside).expect("kept"), "half");
        assert!(!record.exists());
        assert!(name_is_taken(folder.path(), "yk.job.0"));
        assert!(!name_is_taken(folder.path(), "yk.job.1"));
    }
}
