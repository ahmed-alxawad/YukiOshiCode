//! Adds the session metadata column. A build briefly shipped the same column under a later ID, so an existing column
//! is left as it is.

use rusqlite::Transaction;

use super::has_column;
use crate::error::DatabaseError;
use crate::layout::Layout;

pub fn run(tx: &Transaction<'_>, _layout: &Layout) -> Result<(), DatabaseError> {
    if has_column(tx, "session", "metadata")? {
        return Ok(());
    }
    tx.execute_batch("ALTER TABLE `session` ADD `metadata` text;")?;
    Ok(())
}
