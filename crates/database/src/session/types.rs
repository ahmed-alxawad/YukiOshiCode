//! Row types for `session_v2`, `session_message` and `session_part`, plus the query and input types the reads and
//! writes take.
//!
//! JSON columns are kept as `serde_json::Value`, the whole document as stored. A field this version does not know
//! stays in the value and is written back unchanged, so a rewrite of one column never drops another field. Key order
//! is the one thing `Value` does not keep: it is sorted, which JSON readers treat as the same document.

use serde_json::Value;

/// One `session_v2` row, every column in the order the migration creates them.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub project_id: String,
    pub workspace_id: Option<String>,
    pub parent_id: Option<String>,
    pub fork_session_id: Option<String>,
    pub fork_boundary: Option<Value>,
    pub slug: String,
    pub directory: String,
    pub path: Option<String>,
    pub title: Option<String>,
    pub version: String,
    pub share_url: Option<String>,
    pub summary_additions: Option<i64>,
    pub summary_deletions: Option<i64>,
    pub summary_files: Option<i64>,
    pub summary_diffs: Option<Value>,
    pub metadata: Option<Value>,
    pub cost: f64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    pub tokens_reasoning: i64,
    pub tokens_cache_read: i64,
    pub tokens_cache_write: i64,
    pub revert: Option<Value>,
    pub permission: Option<Value>,
    pub permission_mode: Option<String>,
    pub agent: Option<String>,
    pub model: Option<Value>,
    pub time_created: i64,
    pub time_updated: i64,
    pub time_busy: Option<i64>,
    pub time_idle: Option<i64>,
    pub time_viewed: Option<i64>,
    pub idle_outcome: Option<String>,
    pub time_compacting: Option<i64>,
    pub time_archived: Option<i64>,
    pub time_suspended: Option<i64>,
    pub resume_attempts: i64,
    pub claim_owner: Option<String>,
    pub doorbell: bool,
}

/// One `session_message` row. `kind` is the `type` column.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageRow {
    pub id: String,
    pub session_id: String,
    pub kind: String,
    pub seq: i64,
    pub time_created: i64,
    pub time_updated: i64,
    pub data: Value,
}

/// One `session_part` row. `kind` is the `type` column; `call_id` is set for tool parts only.
#[derive(Debug, Clone, PartialEq)]
pub struct PartRow {
    pub message_id: String,
    pub session_id: String,
    pub ordinal: i64,
    pub kind: String,
    pub call_id: Option<String>,
    pub time_created: i64,
    pub time_updated: i64,
    pub data: Value,
}

/// The sort direction of a list. `Previous` reads backwards from an anchor and returns the rows in the order asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Asc,
    Desc,
}

/// Which way a paged read moves from its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

/// Where a list page starts: the session `id` and its `time_updated`, as the TypeScript `ListAnchor`.
#[derive(Debug, Clone, Copy)]
pub struct Anchor<'a> {
    pub id: &'a str,
    pub time: i64,
    pub direction: Direction,
}

/// Which sessions a list covers. A `Project` with a `subpath` matches sessions at that path; `Some("")` is the
/// project root, which also matches rows whose path was never set but whose directory is the project's worktree.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    All,
    Directory(&'a str),
    Project { id: &'a str, subpath: Option<&'a str> },
}

/// A session list request, the storage side of the TypeScript `SessionStore.list` input.
#[derive(Debug, Clone, Copy)]
pub struct SessionQuery<'a> {
    pub scope: Scope<'a>,
    pub workspace_id: Option<&'a str>,
    pub search: Option<&'a str>,
    /// `Some(None)` lists root sessions only; `Some(Some(id))` lists the children of `id`.
    pub parent: Option<Option<&'a str>>,
    pub archived: Option<bool>,
    pub anchor: Option<Anchor<'a>>,
    pub order: Order,
    pub limit: Option<i64>,
}

impl Default for SessionQuery<'_> {
    fn default() -> Self {
        Self {
            scope: Scope::All,
            workspace_id: None,
            search: None,
            parent: None,
            archived: None,
            anchor: None,
            order: Order::Desc,
            limit: None,
        }
    }
}

/// A message page request, the storage side of the TypeScript `MessagesInput`.
#[derive(Debug, Clone, Copy)]
pub struct MessageQuery<'a> {
    pub session_id: &'a str,
    pub kind: Option<&'a str>,
    pub order: Order,
    pub limit: Option<i64>,
    /// The message to page from and the direction to page in.
    pub cursor: Option<(&'a str, Direction)>,
}

/// Token counts and cost to add to a session, as the TypeScript usage projection adds them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub cost: f64,
    pub input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

/// The values of a new session, as the TypeScript `SessionEvent.Created` projection writes them. JSON fields are the
/// stored form the caller has already encoded.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub id: String,
    pub project_id: String,
    pub workspace_id: Option<String>,
    pub parent_id: Option<String>,
    pub slug: String,
    pub directory: String,
    pub path: Option<String>,
    pub title: Option<String>,
    pub agent: Option<String>,
    pub model: Option<Value>,
    pub metadata: Option<Value>,
    pub permission: Option<Value>,
    pub version: String,
    pub time: i64,
}

/// One part of a new message, with the ordinal it takes inside the message.
#[derive(Debug, Clone)]
pub struct NewPart {
    pub ordinal: i64,
    pub kind: String,
    pub call_id: Option<String>,
    pub time_created: i64,
    pub time_updated: i64,
    pub data: Value,
}

/// A new message row and its parts. The caller has already encoded `data` and moved media to blob refs.
#[derive(Debug, Clone)]
pub struct NewMessage {
    pub id: String,
    pub session_id: String,
    pub kind: String,
    pub seq: i64,
    pub time_created: i64,
    pub time_updated: i64,
    pub data: Value,
    pub parts: Vec<NewPart>,
}
