//! Writes to sessions and messages. Each function does what one TypeScript projection step does to the tables (see
//! `packages/core/src/session/projector.ts`): the same columns, the same time columns and the same refusals. A
//! function that changes several rows runs them in one `IMMEDIATE` transaction, so the rows are all written or none
//! are. `IMMEDIATE` takes the write lock at the start, so a transaction never fails halfway because another writer
//! got in between its read and its write.
//!
//! Ids and times come from the caller. The TypeScript code takes them from events, which keeps replay exact; this
//! module does the same, so the golden tests can fix them.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::blob_refs::release_session_refs;
use super::error::SessionError;
use super::read::get_session;
use super::row::json_text;
use super::types::{NewMessage, NewSession, SessionRow, Usage};

/// Creates a session row as `SessionEvent.Created` does. Fails with `AlreadyExists` when the id is taken: the
/// TypeScript projector dies on that case too.
pub fn create_session(conn: &mut Connection, new: &NewSession) -> Result<SessionRow, SessionError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if exists(&tx, &new.id)? {
        return Err(SessionError::AlreadyExists(new.id.clone()));
    }
    tx.execute(
        "INSERT INTO session_v2 (id, project_id, workspace_id, parent_id, slug, directory, path, title, agent, model, \
         metadata, permission, version, time_created, time_updated) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            new.id,
            new.project_id,
            new.workspace_id,
            new.parent_id,
            new.slug,
            new.directory,
            new.path,
            new.title,
            new.agent,
            json_text(new.model.as_ref())?,
            json_text(new.metadata.as_ref())?,
            json_text(new.permission.as_ref())?,
            new.version,
            new.time,
        ],
    )?;
    let row = get_session(&tx, &new.id)?
        .ok_or_else(|| SessionError::Invalid("created session is missing".into()))?;
    tx.commit()?;
    Ok(row)
}

/// Sets the title and `time_updated`. A missing session is not an error, as the TypeScript update does nothing then.
pub fn rename_session(
    conn: &Connection,
    id: &str,
    title: &str,
    time: i64,
) -> Result<(), SessionError> {
    conn.execute(
        "UPDATE session_v2 SET title = ?2, time_updated = ?3 WHERE id = ?1",
        params![id, title, time],
    )?;
    Ok(())
}

/// Archives (`time_archived` set to `time`) or restores a session. Both move `time_updated` to `time`.
pub fn set_archived(
    conn: &Connection,
    id: &str,
    archived: bool,
    time: i64,
) -> Result<(), SessionError> {
    let archived_at = archived.then_some(time);
    conn.execute(
        "UPDATE session_v2 SET time_archived = ?2, time_updated = ?3 WHERE id = ?1",
        params![id, archived_at, time],
    )?;
    Ok(())
}

/// Adds usage to the session totals. `time_updated` stays as it is, as the TypeScript usage projection keeps it.
pub fn add_usage(conn: &Connection, id: &str, usage: Usage) -> Result<(), SessionError> {
    conn.execute(
        "UPDATE session_v2 SET cost = cost + ?2, tokens_input = tokens_input + ?3, tokens_output = tokens_output + ?4, \
         tokens_reasoning = tokens_reasoning + ?5, tokens_cache_read = tokens_cache_read + ?6, \
         tokens_cache_write = tokens_cache_write + ?7, time_updated = time_updated WHERE id = ?1",
        params![
            id,
            usage.cost,
            usage.input,
            usage.output,
            usage.reasoning,
            usage.cache_read,
            usage.cache_write,
        ],
    )?;
    Ok(())
}

/// Deletes a session and everything under it. The blob references it made are released first, and blob rows that
/// nothing references any more are deleted with them. The hashes of the released blob rows come back, so the caller
/// can remove their files after the commit. The rows of the session's messages, parts, inbox and assets go by
/// cascade, as the foreign keys say.
pub fn delete_session(conn: &mut Connection, id: &str) -> Result<Vec<String>, SessionError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let released = release_session_refs(&tx, id)?;
    tx.execute("DELETE FROM session_v2 WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(released)
}

/// Claims a session for `owner`. A claim that already stands keeps its time and passes to `owner`.
pub fn claim(conn: &Connection, id: &str, owner: &str, now: i64) -> Result<(), SessionError> {
    conn.execute(
        "UPDATE session_v2 SET time_suspended = COALESCE(time_suspended, ?2), claim_owner = ?3, \
         time_updated = time_updated WHERE id = ?1",
        params![id, now, owner],
    )?;
    Ok(())
}

/// Releases the claim and the resume count.
pub fn release(conn: &Connection, id: &str) -> Result<(), SessionError> {
    conn.execute(
        "UPDATE session_v2 SET time_suspended = NULL, claim_owner = NULL, resume_attempts = 0, \
         time_updated = time_updated WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

/// Counts one more resume and returns the new total, or `None` when the session does not exist.
pub fn count_resume(conn: &Connection, id: &str) -> Result<Option<i64>, SessionError> {
    let attempts = conn
        .query_row(
            "UPDATE session_v2 SET resume_attempts = resume_attempts + 1, time_updated = time_updated \
             WHERE id = ?1 RETURNING resume_attempts",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(attempts)
}

/// Inserts a message row and its parts in one transaction. The message row keeps the `data` it is given; the parts
/// are separate rows, one per ordinal.
pub fn insert_message(conn: &mut Connection, new: &NewMessage) -> Result<(), SessionError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    insert_message_rows(&tx, new)?;
    tx.commit()?;
    Ok(())
}

/// Links a message to a blob it uses. A link that already exists takes the new `seq`, as the TypeScript upsert does.
pub fn link_blob(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    blob_id: &str,
    seq: i64,
) -> Result<(), SessionError> {
    conn.execute(
        "INSERT INTO blob_ref_v2 (session_id, message_id, blob_id, seq) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (session_id, message_id, blob_id) DO UPDATE SET seq = excluded.seq",
        params![session_id, message_id, blob_id, seq],
    )?;
    Ok(())
}

fn insert_message_rows(tx: &Transaction<'_>, new: &NewMessage) -> Result<(), SessionError> {
    let data = json_text(Some(&new.data))?;
    tx.execute(
        "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            new.id,
            new.session_id,
            new.kind,
            new.seq,
            new.time_created,
            new.time_updated,
            data
        ],
    )?;
    for part in &new.parts {
        let part_data = serde_json::to_string(&part.data)?;
        tx.execute(
            "INSERT INTO session_part (message_id, session_id, ordinal, type, call_id, time_created, time_updated, data) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                new.id,
                new.session_id,
                part.ordinal,
                part.kind,
                part.call_id,
                part.time_created,
                part.time_updated,
                part_data,
            ],
        )?;
    }
    Ok(())
}

fn exists(conn: &Connection, id: &str) -> Result<bool, SessionError> {
    let found: Option<i64> = conn
        .query_row("SELECT 1 FROM session_v2 WHERE id = ?1", [id], |row| row.get(0))
        .optional()?;
    Ok(found.is_some())
}
