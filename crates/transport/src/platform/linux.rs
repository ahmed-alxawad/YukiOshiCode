//! Facts about other processes on Linux, read from /proc. Any user may read the status of any
//! process. The environment of another user's process is refused, which counts as unknown.

use std::fs;

/// Marks are read from /proc/<pid>/environ.
pub(crate) const MARKS_READABLE: bool = true;

/// What /proc/<pid>/status tells about a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Status {
    pub ppid: u32,
    pub uid: u32,
    /// Start time in clock ticks since boot. Children always start after their parents.
    pub started: u64,
}

/// `None` when the process is gone or its status cannot be read.
pub(crate) fn status(pid: u32) -> Option<Status> {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let mut ppid = None;
    let mut uid = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("PPid:") {
            ppid = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("Uid:") {
            // The real user comes first; the others are the effective, saved and filesystem ids.
            uid = value.split_whitespace().next().and_then(|id| id.parse().ok());
        }
    }
    Some(Status { ppid: ppid?, uid: uid?, started: start_time(pid)? })
}

/// Field 22 of /proc/<pid>/stat. The command name in field 2 may hold spaces and parentheses, so the
/// fields are counted from its last ')'. Field 3 comes first after it, so field 22 is the 20th.
fn start_time(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_name = text.rsplit_once(')')?.1;
    after_name.split_whitespace().nth(19)?.parse().ok()
}

/// Whether the environment the process started with has `key` set. `None` when it is unreadable.
pub(crate) fn environ_has(pid: u32, key: &str) -> Option<bool> {
    let bytes = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let prefix = format!("{key}=");
    Some(bytes.split(|&byte| byte == 0).any(|entry| entry.starts_with(prefix.as_bytes())))
}
