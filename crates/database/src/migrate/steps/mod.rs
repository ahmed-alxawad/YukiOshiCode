//! Migration steps whose logic is written in Rust. Plain SQL steps are generated into `migrations/` instead.

pub mod blob_catalog;
pub mod blob_hash;
pub mod blob_hash_cleanup;
pub mod legacy_credentials;
pub mod loose_psylocke;
pub mod session_asset;
pub mod session_metadata;
pub mod workspace_name;

use std::path::PathBuf;

use rusqlite::{OptionalExtension, Transaction};

use crate::error::DatabaseError;
use crate::layout::Layout;

/// The folder under the data folder where blob files live.
pub(crate) fn blob_dir(layout: &Layout) -> PathBuf {
    layout.data_dir.join("blobs")
}

/// Whether `table` has a column named `column`. A missing table has no columns.
pub(crate) fn has_column(
    tx: &Transaction<'_>,
    table: &str,
    column: &str,
) -> Result<bool, DatabaseError> {
    let found = tx
        .query_row("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2", (table, column), |_| {
            Ok(())
        })
        .optional()?;
    Ok(found.is_some())
}
