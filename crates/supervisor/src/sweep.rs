// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/sweep.rs at commit b7a5ad18f4c9. Kept: the token per
// child, the record file that outlives a crashed owner, and ending by token.
// Changed: one record per child, no start-time filter and no parent walk
// (only processes that carry the mark are ended), and the process scan is
// in `platform`.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use crate::platform;

/// Folder inside the state folder that holds one record per running child.
const RECORDS: &str = "children";

/// A new token for one child: random, so no two children, not even across restarts, share it.
pub(crate) fn new_token() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

fn random_u64() -> u64 {
    // Each RandomState is keyed from the operating system's random source.
    RandomState::new().build_hasher().finish()
}

/// Writes the record before the child starts, so a crash in between still leaves something to find.
pub(crate) fn record(state_dir: &Path, token: &str) -> io::Result<PathBuf> {
    let dir = state_dir.join(RECORDS);
    create_private_dir(&dir)?;
    let path = dir.join(token);
    create_private_file(&path)?;
    Ok(path)
}

/// The folder lists the tokens by name, so other users must not see it.
#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map(drop)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> io::Result<()> {
    fs::File::create(path).map(drop)
}

/// Writes the placeholders of a child into its record, one path per line, so that a backend that
/// dies before the child ends leaves the list behind for the next start.
pub(crate) fn note_placeholders(record: &Path, paths: &[PathBuf]) -> io::Result<()> {
    use std::io::Write;
    if paths.is_empty() {
        return Ok(());
    }
    let mut file = fs::OpenOptions::new().append(true).open(record)?;
    for path in paths {
        let text = path.to_string_lossy();
        if text.contains('\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a placeholder path has a line break",
            ));
        }
        writeln!(file, "{text}")?;
    }
    Ok(())
}

/// The placeholders listed in a record. A record that cannot be read lists none.
fn placeholders_of(record: &Path) -> Vec<PathBuf> {
    fs::read_to_string(record)
        .map(|text| text.lines().filter(|line| !line.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// Removes a record once its child has ended. A record that is already gone is what we want,
/// and a record that stays is ended again at the next start, so errors are not reported.
pub(crate) fn forget(path: &Path) {
    let _ = fs::remove_file(path);
}

/// A record of one child: its token, and the file that holds it.
type Record = (String, PathBuf);

/// Ends the marked processes of every record in the state folder, then removes the records.
/// Records from a backend that was running are its leftovers, and nothing else is ended.
pub(crate) fn sweep_leftovers(state_dir: &Path) -> io::Result<()> {
    end_and_remove(&records_in(state_dir)?)
}

fn records_in(state_dir: &Path) -> io::Result<Vec<Record>> {
    let dir = state_dir.join(RECORDS);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut records = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(token) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            records.push((token, entry.path()));
        }
    }
    Ok(records)
}

/// Ends the marked processes of all `records` together, then removes them. The order of the records
/// does not matter: every process is ended before any record is removed.
fn end_and_remove(records: &[Record]) -> io::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let tokens: Vec<&str> = records.iter().map(|(token, _)| token.as_str()).collect();
    platform::end_marked(&tokens);
    remove_placeholders(records);
    remove_records(records)
}

/// Removes the placeholders that the records list, when they are still empty, and then the records.
/// A placeholder with anything in it stays, and is not reported as an error.
fn remove_placeholders(records: &[Record]) {
    for (_, path) in records {
        for placeholder in placeholders_of(path) {
            yukioshi_agent_sandbox::remove_placeholder(&placeholder);
        }
    }
}

/// Removes the records once their processes are ended. Every record is tried, so one that cannot be
/// removed does not leave the others behind; the first failure is reported.
fn remove_records(records: &[Record]) -> io::Result<()> {
    let mut failure = None;
    for (_, path) in records {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                failure.get_or_insert_with(|| {
                    io::Error::other(format!(
                        "cannot remove {}; delete it by hand and start again: {error}",
                        path.display()
                    ))
                });
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use yukioshi_agent_protocol::AGENT_MARK_ENV;

    #[test]
    fn tokens_are_hex_and_differ() {
        let (first, second) = (new_token(), new_token());
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn a_crashed_backends_placeholders_go_when_empty_and_stay_when_used() {
        let state = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let empty_folder = project.path().join(".claude");
        let empty_file = project.path().join(".envrc");
        let used_folder = project.path().join(".vscode");
        fs::create_dir(&empty_folder).unwrap();
        fs::write(&empty_file, "").unwrap();
        fs::create_dir(&used_folder).unwrap();
        fs::write(used_folder.join("settings.json"), "kept").unwrap();
        let record = record(state.path(), &new_token()).unwrap();
        note_placeholders(
            &record,
            &[empty_folder.clone(), empty_file.clone(), used_folder.clone()],
        )
        .unwrap();
        // The backend died before the child ended: the record is all that is left.
        sweep_leftovers(state.path()).unwrap();
        assert!(!empty_folder.exists(), "an empty folder that the record lists goes");
        assert!(!empty_file.exists(), "an empty file that the record lists goes");
        assert!(used_folder.join("settings.json").is_file(), "a folder with content stays");
        assert!(!record.exists(), "the record goes with them");
    }

    #[test]
    fn records_are_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let path = record(root.path(), &new_token()).unwrap();
        let dir_mode = fs::metadata(path.parent().unwrap()).unwrap().permissions().mode();
        let file_mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(dir_mode & 0o777, 0o700, "the token names are listed by the folder");
        assert_eq!(file_mode & 0o777, 0o600);
    }

    #[test]
    fn a_missing_state_folder_has_no_leftovers() {
        let root = tempfile::tempdir().unwrap();
        assert!(sweep_leftovers(&root.path().join("never-created")).is_ok());
    }

    #[test]
    fn many_leftover_records_share_one_grace_period() {
        let root = tempfile::tempdir().unwrap();
        for _ in 0..8 {
            record(root.path(), &new_token()).unwrap();
        }
        let started = std::time::Instant::now();
        sweep_leftovers(root.path()).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "one grace per record");
    }

    #[test]
    fn a_record_that_cannot_be_removed_does_not_keep_the_others_from_being_ended() {
        let root = tempfile::tempdir().unwrap();
        // A folder where a record file should be: it cannot be removed as a file. It comes first in
        // the list on purpose, so the test does not depend on the order the folder lists its files.
        let stuck_token = new_token();
        let stuck = root.path().join(RECORDS).join(&stuck_token);
        fs::create_dir_all(&stuck).unwrap();
        let token = new_token();
        let marked_record = record(root.path(), &token).unwrap();
        let mut leftover = std::process::Command::new("sleep")
            .arg("600")
            .env(AGENT_MARK_ENV, &token)
            .spawn()
            .unwrap();

        let outcome = end_and_remove(&[(stuck_token, stuck), (token, marked_record)]);
        let ended = leftover.try_wait().unwrap().is_some();
        if !ended {
            let _ = leftover.kill();
            let _ = leftover.wait();
        }

        assert!(ended, "the marked process of the other record was not ended");
        assert!(outcome.is_err(), "the record that stays is reported");
    }
}
