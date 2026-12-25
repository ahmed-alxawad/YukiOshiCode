//! Plain-file store for the jobs of the agent backend.
//!
//! Each job has a folder with a `record.json` and an `events.jsonl` log. Records are replaced in
//! one step, and a log may end with a half-written line, which readers drop. One backend at a time
//! may open a folder; the lock is held by the operating system and released when the process ends.

mod atomic;
mod ids;
mod log;
mod store;

#[cfg(unix)]
#[path = "unix.rs"]
mod sys;
#[cfg(not(unix))]
#[path = "windows.rs"]
mod sys;

pub use store::FileStore;
