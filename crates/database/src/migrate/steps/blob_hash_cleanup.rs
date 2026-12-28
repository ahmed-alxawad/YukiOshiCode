//! Removes the old blob file names that `blob_hash` linked to their hashes, once that has committed. A missing file
//! is already removed, so rerunning is safe.

use std::fs;
use std::io::ErrorKind;

use rusqlite::Transaction;

use super::blob_dir;
use crate::error::DatabaseError;
use crate::layout::Layout;

pub fn run(tx: &Transaction<'_>, layout: &Layout) -> Result<(), DatabaseError> {
    let directory = blob_dir(layout);
    let mut statement = tx.prepare("SELECT id FROM blob_v2")?;
    let ids: Vec<String> =
        statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    for id in ids {
        match fs::remove_file(directory.join(id)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
