//! Maps table rows to the types in `types.rs`. Columns are read by position, in the order of the column lists below, so
//! a row is read without a name lookup per cell. A test in `tests/session.rs` checks that each list names the columns
//! this file reads at each position, so a change to one list without the other fails there.

use rusqlite::Row;
use serde_json::Value;

use super::error::SessionError;
use super::types::{MessageRow, PartRow, SessionRow};

pub const SESSION_COLUMNS: &str = "id, project_id, workspace_id, parent_id, fork_session_id, fork_boundary, slug, \
    directory, path, title, version, share_url, summary_additions, summary_deletions, summary_files, summary_diffs, \
    metadata, cost, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, tokens_cache_write, revert, \
    permission, permission_mode, agent, model, time_created, time_updated, time_busy, time_idle, time_viewed, \
    idle_outcome, time_compacting, time_archived, time_suspended, resume_attempts, claim_owner, doorbell";

pub const MESSAGE_COLUMNS: &str = "id, session_id, type, seq, time_created, time_updated, data";

pub const PART_COLUMNS: &str =
    "message_id, session_id, ordinal, type, call_id, time_created, time_updated, data";

/// The column names of `SESSION_COLUMNS`, in position order.
pub const SESSION_NAMES: [&str; 40] = [
    "id",
    "project_id",
    "workspace_id",
    "parent_id",
    "fork_session_id",
    "fork_boundary",
    "slug",
    "directory",
    "path",
    "title",
    "version",
    "share_url",
    "summary_additions",
    "summary_deletions",
    "summary_files",
    "summary_diffs",
    "metadata",
    "cost",
    "tokens_input",
    "tokens_output",
    "tokens_reasoning",
    "tokens_cache_read",
    "tokens_cache_write",
    "revert",
    "permission",
    "permission_mode",
    "agent",
    "model",
    "time_created",
    "time_updated",
    "time_busy",
    "time_idle",
    "time_viewed",
    "idle_outcome",
    "time_compacting",
    "time_archived",
    "time_suspended",
    "resume_attempts",
    "claim_owner",
    "doorbell",
];

/// Reads a JSON column at `index`. SQL NULL is `None`. Text that is not JSON is an error, as the TypeScript JSON mode
/// throws on it.
pub fn json_column(row: &Row<'_>, index: usize) -> Result<Option<Value>, SessionError> {
    let text: Option<String> = row.get(index)?;
    text.map(|text| serde_json::from_str(&text).map_err(SessionError::from)).transpose()
}

/// Reads a JSON column that must be present, as the `data` columns are.
pub fn required_json(row: &Row<'_>, index: usize) -> Result<Value, SessionError> {
    let text: String = row.get(index)?;
    Ok(serde_json::from_str(&text)?)
}

/// Encodes a JSON value for a column. `None` becomes SQL NULL.
pub fn json_text(value: Option<&Value>) -> Result<Option<String>, SessionError> {
    value.map(|value| serde_json::to_string(value).map_err(SessionError::from)).transpose()
}

pub fn session_from_row(row: &Row<'_>) -> Result<SessionRow, SessionError> {
    Ok(SessionRow {
        id: row.get(0)?,
        project_id: row.get(1)?,
        workspace_id: row.get(2)?,
        parent_id: row.get(3)?,
        fork_session_id: row.get(4)?,
        fork_boundary: json_column(row, 5)?,
        slug: row.get(6)?,
        directory: row.get(7)?,
        path: row.get(8)?,
        title: row.get(9)?,
        version: row.get(10)?,
        share_url: row.get(11)?,
        summary_additions: row.get(12)?,
        summary_deletions: row.get(13)?,
        summary_files: row.get(14)?,
        summary_diffs: json_column(row, 15)?,
        metadata: json_column(row, 16)?,
        cost: row.get(17)?,
        tokens_input: row.get(18)?,
        tokens_output: row.get(19)?,
        tokens_reasoning: row.get(20)?,
        tokens_cache_read: row.get(21)?,
        tokens_cache_write: row.get(22)?,
        revert: json_column(row, 23)?,
        permission: json_column(row, 24)?,
        permission_mode: row.get(25)?,
        agent: row.get(26)?,
        model: json_column(row, 27)?,
        time_created: row.get(28)?,
        time_updated: row.get(29)?,
        time_busy: row.get(30)?,
        time_idle: row.get(31)?,
        time_viewed: row.get(32)?,
        idle_outcome: row.get(33)?,
        time_compacting: row.get(34)?,
        time_archived: row.get(35)?,
        time_suspended: row.get(36)?,
        resume_attempts: row.get(37)?,
        claim_owner: row.get(38)?,
        doorbell: row.get(39)?,
    })
}

pub fn message_from_row(row: &Row<'_>) -> Result<MessageRow, SessionError> {
    Ok(MessageRow {
        id: row.get(0)?,
        session_id: row.get(1)?,
        kind: row.get(2)?,
        seq: row.get(3)?,
        time_created: row.get(4)?,
        time_updated: row.get(5)?,
        data: required_json(row, 6)?,
    })
}

pub fn part_from_row(row: &Row<'_>) -> Result<PartRow, SessionError> {
    Ok(PartRow {
        message_id: row.get(0)?,
        session_id: row.get(1)?,
        ordinal: row.get(2)?,
        kind: row.get(3)?,
        call_id: row.get(4)?,
        time_created: row.get(5)?,
        time_updated: row.get(6)?,
        data: required_json(row, 7)?,
    })
}
