//! Imports the sign-ins of the older credentials file. This version does not import them: the older version must
//! open the database first. A file that exists, or cannot be checked, stops the migration with nothing changed.

use std::fs;
use std::io::ErrorKind;

use rusqlite::Transaction;

use crate::error::DatabaseError;
use crate::layout::Layout;

pub fn run(_tx: &Transaction<'_>, layout: &Layout) -> Result<(), DatabaseError> {
    let path = layout.data_dir.join("auth.json");
    match fs::metadata(&path) {
        Ok(_) => Err(DatabaseError::LegacyCredentials(path)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(DatabaseError::LegacyCredentials(path)),
    }
}
