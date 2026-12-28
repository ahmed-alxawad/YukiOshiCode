//! Whether a process was started by one of a supervisor's children.

use std::io;

/// A process as the caller of the check saw it: its id, and the start time read at the same
/// time. The pair identifies one process while it lives. A process id can be used again after
/// its process ends, so the start time is compared before an answer is trusted.
///
/// `started` is measured in the units of the system that produced it, and is only compared
/// on that same system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessId {
    pub pid: u32,
    pub started: u64,
}

/// Answers whether a process belongs to a child that a supervisor started: a process group
/// on Unix, a job object on Windows.
///
/// What it can do: it finds a child that stripped its mark from its environment, or whose
/// parent has ended, because the child keeps its group or job. It is what keeps agents from
/// starting each other without end.
///
/// What it cannot do: it is not a barrier against a hostile program of the same user. Such a
/// program can leave the group or job, or call the backend directly. The sandbox is the barrier.
///
/// `Err` means the answer is unknown. Callers must treat that as "a child", never as "not a child".
pub trait Membership: Send + Sync {
    fn contains(&self, process: ProcessId) -> io::Result<bool>;
}
