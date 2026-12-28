//! Facts about other processes where they are not read yet (macOS and Windows). Every answer is
//! unknown, so each caller counts as an agent's child. Until these are read, the user's own
//! programs cannot start jobs there. This is the safe side, not the final behaviour.

/// Marks are not read here, so the membership check is the only evidence.
pub(crate) const MARKS_READABLE: bool = false;

/// Same shape as the Linux one, so the walk in `peer.rs` is shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Status {
    pub ppid: u32,
    pub uid: u32,
    pub started: u64,
}

pub(crate) fn status(_pid: u32) -> Option<Status> {
    None
}

pub(crate) fn environ_has(_pid: u32, _key: &str) -> Option<bool> {
    None
}
