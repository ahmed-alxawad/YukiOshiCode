//! Creates the session asset index. Two drafts released it under earlier IDs; their derived cache is dropped, and
//! the automation timeout column they also dropped is added back. The list rebuilds the cache from messages.

use rusqlite::{OptionalExtension, Transaction};

use super::has_column;
use crate::error::DatabaseError;
use crate::layout::Layout;

const CREATE: &str = include_str!("../../../migrations/20261211112203_session_asset.sql");

pub fn run(tx: &Transaction<'_>, _layout: &Layout) -> Result<(), DatabaseError> {
    let draft: Option<String> = tx
        .query_row(
            "SELECT id FROM migration WHERE id IN ('20261210185440_session_asset', '20261211110435_session_asset')",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if draft.is_some() {
        tx.execute_batch("DROP TABLE IF EXISTS session_asset")?;
        if !has_column(tx, "automation", "timeout")? {
            tx.execute_batch("ALTER TABLE automation ADD timeout text")?;
        }
    }
    tx.execute_batch(CREATE)?;
    Ok(())
}
