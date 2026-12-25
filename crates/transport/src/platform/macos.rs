//! Facts about other processes on macOS. The status comes from proc_pidinfo, and the environment
//! from the reader shared with the supervisor. Any user may read the status of any process; the
//! environment of another user's process is refused, which counts as unknown.

use yukioshi_agent_protocol::macos_env::environment;

/// What proc_pidinfo tells about a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Status {
    pub ppid: u32,
    pub uid: u32,
    /// Start time in microseconds since the epoch.
    pub started: u64,
}

/// Marks are read from the environment of a process.
pub(crate) const MARKS_READABLE: bool = true;

/// `None` when the process is gone or its status cannot be read.
pub(crate) fn status(pid: u32) -> Option<Status> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is a proc_bsdinfo, and its size is passed with it.
    let got = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if got != size {
        return None;
    }
    Some(Status {
        ppid: info.pbi_ppid,
        uid: info.pbi_uid,
        started: info
            .pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec),
    })
}

/// Whether the environment the process started with has `key` set. `None` when it is unreadable.
pub(crate) fn environ_has(pid: u32, key: &str) -> Option<bool> {
    let env = environment(i32::try_from(pid).ok()?)?;
    let prefix = format!("{key}=");
    Some(env.split(|&byte| byte == 0).any(|entry| entry.starts_with(prefix.as_bytes())))
}
