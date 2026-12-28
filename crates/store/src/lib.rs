//! Plain-file store for the jobs of the agent backend.
//!
//! Each job has a folder with a `record.json` and an `events.jsonl` log. Records are replaced in
//! one step, and a log may end with a half-written line, which readers drop. One backend at a time
//! may open a folder; the lock is held by the operating system and released when the process ends.

#[cfg(any(windows, test))]
mod acl;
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

use std::{io, path::Path};

pub use store::FileStore;

/// Creates a folder that only this user can enter, or makes an existing one private, the way the
/// store makes its own folders. Its parent must exist. Fails with the reason when the folder cannot
/// be made private, for example when it is a link.
pub fn private_folder(path: &Path) -> io::Result<()> {
    sys::create_private_dir(path)?;
    sys::restrict_dir(path)
}
