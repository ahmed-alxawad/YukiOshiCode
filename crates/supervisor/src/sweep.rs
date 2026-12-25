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
    fs::create_dir_all(&dir)?;
    let path = dir.join(token);
    fs::File::create(&path)?;
    Ok(path)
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
    remove_records(records)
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
