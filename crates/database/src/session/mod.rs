//! Sessions, their messages and their parts in the session database. Follows the table code in
//! `packages/core/src/session/` (`sql.ts`, `projector.ts`, `store.ts`, `blob.ts`) and the schema in
//! `packages/core/src/database/schema.gen.ts`.
//!
//! Map of the tables this module reads and writes:
//!
//! | table | key | who writes (TypeScript) | who reads | invariants |
//! |---|---|---|---|---|
//! | `session_v2` | `id` | projector: Created, Renamed, Archived, Unarchived, UsageRecorded, Deleted, claim and release in the store | store `get`/`list`, job and session queries | `project_id` must exist; `time_updated` orders lists and moves only on real changes; claim and resume bookkeeping keep `time_updated` |
//! | `session_message` | `id`; unique `(session_id, seq)` | projector, per durable event, `seq` is the event's sequence | store `messages`, `message`, `last_model`, paging | `seq` is unique per session; an assistant row keeps an empty `content` when its parts are in `session_part` |
//! | `session_part` | `(message_id, ordinal)` | projector, with its message | store `messages` (parts in ordinal order) | `call_id` is set for tool parts only; removed with its message |
//! | `blob_ref_v2` | `(session_id, message_id, blob_id)` | blob module, when a message links a blob | release on message or session removal | a ref leaves with its session; a blob row no ref names is removed |
//! | `blob_ref`, `blob` | legacy `(session_id, message_id, hash)`, `hash` | none now | release only | same rule as `blob_ref_v2` |
//!
//! `session_v2` JSON columns (`metadata`, `permission`, `model`, `revert`, `fork_boundary`, `summary_diffs`) are kept as
//! whole documents. Unknown fields survive a rewrite of another column.
//!
//! Not in this module yet: decoding message rows into the TypeScript message shape, the event log, forks and reverts,
//! moves, search, the inbox, session assets, instruction tables, the execution owner and abandoned-subtree sweep, and
//! media externalisation. The caller passes encoded `data` and ids in.

pub mod blob_refs;
pub mod error;
pub mod read;
pub mod row;
pub mod types;
pub mod write;

pub use error::SessionError;
pub use read::{
    get_session, last_model, list_sessions, message, message_rows, messages_with_parts, parts_of,
};
pub use types::{
    Anchor, Direction, MessageQuery, MessageRow, NewMessage, NewPart, NewSession, Order, PartRow,
    Scope, SessionQuery, SessionRow, Usage,
};
pub use write::{
    add_usage, claim, count_resume, create_session, delete_session, insert_message, link_blob,
    release, rename_session, set_archived,
};
