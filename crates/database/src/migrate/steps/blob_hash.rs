//! Gives each blob the SHA-256 of its bytes and names the blob file after that hash, so equal bytes share one file.
//! The old files are linked, not moved, so a rerun after a failed commit still finds every file; the next step
//! removes the old names.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::Path;

use rusqlite::Transaction;
use sha2::{Digest, Sha256};

use super::blob_dir;
use crate::error::DatabaseError;
use crate::layout::Layout;

const CREATE: &str = "
        CREATE TABLE `__new_blob_v2` (
          `id` text PRIMARY KEY,
          `session_id` text,
          `hash` text NOT NULL,
          `mime` text NOT NULL,
          `bytes` integer NOT NULL,
          `name` text,
          `width` integer,
          `height` integer,
          `duration_ms` integer,
          `metadata` text,
          `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL
        );
      ";

const COPY: &str = "INSERT INTO __new_blob_v2 (id, session_id, hash, mime, bytes, name, width, height, duration_ms, metadata, time_created, time_updated) \
    SELECT id, session_id, ?2, mime, bytes, name, width, height, duration_ms, metadata, time_created, time_updated \
    FROM blob_v2 WHERE id = ?1";

const HASH_INDEX: &str = "CREATE INDEX `blob_v2_hash_idx` ON `blob_v2` (`hash`);";
const SESSION_INDEX: &str = "CREATE INDEX `blob_v2_session_idx` ON `blob_v2` (`session_id`,`time_created`) WHERE \"blob_v2\".\"session_id\" is not null;";

pub fn run(tx: &Transaction<'_>, layout: &Layout) -> Result<(), DatabaseError> {
    let directory = blob_dir(layout);
    tx.execute_batch(CREATE)?;
    let ids = blob_ids(tx)?;
    let hashed = hash_files(&directory, ids)?;
    for (id, hash) in &hashed {
        tx.execute(COPY, (id, hash))?;
    }
    tx.execute_batch("DROP TABLE `blob_v2`;")?;
    tx.execute_batch("ALTER TABLE `__new_blob_v2` RENAME TO `blob_v2`;")?;
    tx.execute_batch(HASH_INDEX)?;
    tx.execute_batch(SESSION_INDEX)?;
    for (id, hash) in &hashed {
        link_once(&directory.join(id), &directory.join(hash))?;
    }
    Ok(())
}

fn blob_ids(tx: &Transaction<'_>) -> Result<Vec<String>, DatabaseError> {
    let mut statement = tx.prepare("SELECT id FROM blob_v2")?;
    let ids = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    Ok(ids)
}

// A lock or a full file table clears up on its own, so those errors stop the migration, which rolls back and runs
// again at the next start. Any other unreadable file (missing or permanently unreadable) drops its row, so the
// server still starts.
fn hash_files(directory: &Path, ids: Vec<String>) -> Result<Vec<(String, String)>, DatabaseError> {
    let mut hashed = Vec::with_capacity(ids.len());
    for id in ids {
        match sha256_of(&directory.join(&id)) {
            Ok(hash) => hashed.push((id, hash)),
            Err(error) if is_transient(&error) => return Err(error.into()),
            Err(_) => {}
        }
    }
    Ok(hashed)
}

fn sha256_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Errors that clear up on their own: busy or in-use files, and running out of file handles.
fn is_transient(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| transient_codes().contains(&code))
}

#[cfg(target_os = "linux")]
fn transient_codes() -> [i32; 4] {
    // EAGAIN, EBUSY, ENFILE, EMFILE
    [11, 16, 23, 24]
}

#[cfg(all(unix, not(target_os = "linux")))]
fn transient_codes() -> [i32; 4] {
    // EAGAIN, EBUSY, ENFILE, EMFILE on the BSD family, including macOS
    [35, 16, 23, 24]
}

#[cfg(windows)]
fn transient_codes() -> [i32; 4] {
    // ERROR_TOO_MANY_OPEN_FILES, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_BUSY
    [4, 32, 33, 170]
}

#[cfg(not(any(unix, windows)))]
fn transient_codes() -> [i32; 0] {
    []
}

/// A file system without hard links gets a copy instead, renamed into place so the hash file only appears whole.
fn link_once(from: &Path, to: &Path) -> Result<(), DatabaseError> {
    match fs::hard_link(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(_) => {
            let part = to.with_file_name(format!(
                "{}.{}.part",
                to.file_name().unwrap_or_default().to_string_lossy(),
                from.file_name().unwrap_or_default().to_string_lossy()
            ));
            fs::copy(from, &part)?;
            fs::rename(&part, to)?;
            Ok(())
        }
    }
}
