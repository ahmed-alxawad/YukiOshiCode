//! Creates the blob catalog and gives every blob file from the store before it a row, so videos made earlier stay
//! readable. Their type is read from the file's first bytes, as a new write reads it.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use rusqlite::Transaction;

use super::blob_dir;
use crate::error::DatabaseError;
use crate::layout::Layout;
use crate::media_type;

const CREATE: &str = "
        CREATE TABLE `blob_v2` (
          `id` text PRIMARY KEY,
          `session_id` text,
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

const INDEX: &str = "CREATE INDEX `blob_v2_session_idx` ON `blob_v2` (`session_id`,`time_created`) WHERE \"blob_v2\".\"session_id\" is not null;";

pub fn run(tx: &Transaction<'_>, layout: &Layout) -> Result<(), DatabaseError> {
    tx.execute_batch(CREATE)?;
    tx.execute_batch(INDEX)?;
    adopt_legacy_blobs(tx, &blob_dir(layout))
}

// Blob files are named by their ID, so only names that match the ID pattern are adopted.
fn adopt_legacy_blobs(tx: &Transaction<'_>, directory: &Path) -> Result<(), DatabaseError> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(());
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| is_blob_id(name))
        .collect();
    names.sort();
    for id in names {
        // A file that cannot be read is left out rather than holding up the upgrade.
        let Some(legacy) = read_legacy(&directory.join(&id)) else {
            continue;
        };
        tx.execute(
            "INSERT OR IGNORE INTO blob_v2 (id, mime, bytes, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?4)",
            (&id, legacy.mime, legacy.bytes, legacy.time),
        )?;
    }
    Ok(())
}

struct LegacyBlob {
    mime: &'static str,
    bytes: i64,
    time: i64,
}

fn read_legacy(path: &Path) -> Option<LegacyBlob> {
    let metadata = fs::metadata(path).ok()?;
    let mut head = Vec::with_capacity(64);
    File::open(path).ok()?.take(64).read_to_end(&mut head).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(LegacyBlob {
        mime: media_type::detect(&head).unwrap_or("application/octet-stream"),
        bytes: i64::try_from(metadata.len()).ok()?,
        time: (modified.as_secs_f64() * 1000.0).round() as i64,
    })
}

/// The ID pattern from `packages/schema/src/blob-store.ts`: `blob_`, twelve lowercase hex digits, fourteen letters
/// or digits.
pub(crate) fn is_blob_id(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 31
        && bytes.starts_with(b"blob_")
        && bytes[5..17].iter().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        && bytes[17..].iter().all(u8::is_ascii_alphanumeric)
}
