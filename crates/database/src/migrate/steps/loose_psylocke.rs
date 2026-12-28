//! The large restructuring of the session tables. Two lineages reach it. A database that completed the previous V2
//! lineage keeps its V2 tables, which are renamed in place. Any other database gets the current tables, and its
//! session history moves to the new message table.

use rusqlite::{OptionalExtension, Transaction};

use crate::error::DatabaseError;
use crate::layout::Layout;

const PREVIOUS_V2_MARKER: &str = "20260730195856_optional_session_title";

const RENAME_STATEMENTS: &str =
    include_str!("../../../migrations/20260804233008_loose_psylocke.rename.sql");
const CREATE_STATEMENTS: &str =
    include_str!("../../../migrations/20260804233008_loose_psylocke.create.sql");
const V1_API_STATEMENTS: &str =
    include_str!("../../../migrations/20260804233008_loose_psylocke.v1_api.sql");
const REST_STATEMENTS: &str =
    include_str!("../../../migrations/20260804233008_loose_psylocke.rest.sql");

pub fn run(tx: &Transaction<'_>, _layout: &Layout) -> Result<(), DatabaseError> {
    if previous_v2_marker_recorded(tx)? {
        return rename_previous_v2(tx);
    }
    tx.execute_batch(CREATE_STATEMENTS)?;
    // V1's /api/session wrote directly to session_message. Those rows have no message or part to replay from, so
    // they are kept in their own table before the foreign key change.
    if session_message_has_rows(tx)? {
        tx.execute_batch(V1_API_STATEMENTS)?;
    }
    tx.execute_batch(REST_STATEMENTS)?;
    Ok(())
}

fn previous_v2_marker_recorded(tx: &Transaction<'_>) -> Result<bool, DatabaseError> {
    let found = tx
        .query_row("SELECT id FROM migration WHERE id = ?1", [PREVIOUS_V2_MARKER], |_| Ok(()))
        .optional()?;
    Ok(found.is_some())
}

fn session_message_has_rows(tx: &Transaction<'_>) -> Result<bool, DatabaseError> {
    let found = tx.query_row("SELECT 1 FROM session_message LIMIT 1", [], |_| Ok(())).optional()?;
    Ok(found.is_some())
}

fn rename_previous_v2(tx: &Transaction<'_>) -> Result<(), DatabaseError> {
    let v1_only = tx
        .query_row(
            "SELECT 1 FROM message WHERE NOT EXISTS (SELECT 1 FROM session_message WHERE session_message.session_id = message.session_id) LIMIT 1",
            [],
            |_| Ok(()),
        )
        .optional()?;
    if v1_only.is_some() {
        return Err(DatabaseError::V1OnlyHistory);
    }
    tx.execute_batch(RENAME_STATEMENTS)?;
    Ok(())
}
