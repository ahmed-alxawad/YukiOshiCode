//! Release of the blob references a session holds, following `packages/core/src/session/blob.ts` (`releaseSession`).
//! Two generations of tables are handled: `blob_ref_v2` with `blob_v2`, and the older `blob_ref` with `blob`. The
//! blob files on disk are not touched here; the hashes of the removed `blob_v2` rows are returned for the caller.

use std::collections::HashSet;

use rusqlite::{Connection, params};

use super::error::SessionError;

/// Deletes the session's references and every blob row that no reference names any more. Returns the hashes of the
/// removed `blob_v2` rows.
pub fn release_session_refs(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<String>, SessionError> {
    let released_ids = collect_ids(
        conn,
        "DELETE FROM blob_ref_v2 WHERE session_id = ?1 RETURNING blob_id",
        session_id,
    )?;
    let mut removed = Vec::new();
    for blob_id in &released_ids {
        let mut statement = conn.prepare_cached(
            "DELETE FROM blob_v2 WHERE id = ?1 AND NOT EXISTS \
             (SELECT 1 FROM blob_ref_v2 WHERE blob_ref_v2.blob_id = blob_v2.id) RETURNING hash",
        )?;
        let mut rows = statement.query(params![blob_id])?;
        while let Some(row) = rows.next()? {
            removed.push(row.get(0)?);
        }
    }
    release_legacy_refs(conn, session_id)?;
    Ok(removed)
}

fn release_legacy_refs(conn: &Connection, session_id: &str) -> Result<(), SessionError> {
    let released_hashes =
        collect_ids(conn, "DELETE FROM blob_ref WHERE session_id = ?1 RETURNING hash", session_id)?;
    for hash in &released_hashes {
        conn.execute(
            "DELETE FROM blob WHERE hash = ?1 AND NOT EXISTS (SELECT 1 FROM blob_ref WHERE blob_ref.hash = blob.hash)",
            params![hash],
        )?;
    }
    Ok(())
}

/// The distinct values of the first column a statement returns, in the order it returns them.
fn collect_ids(
    conn: &Connection,
    sql: &str,
    session_id: &str,
) -> Result<Vec<String>, SessionError> {
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query(params![session_id])?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut ids: Vec<String> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    Ok(ids)
}
