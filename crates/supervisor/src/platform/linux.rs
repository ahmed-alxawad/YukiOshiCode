// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/sweep.rs (`processes`, `environ`, `members`) at commit
// b7a5ad18f4c9. Changed: only processes whose environment holds the exact mark
// are returned; the parent walk is dropped, because a process without the mark
// is never ended. The parent-death signal is new.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;

use tokio::process::Command;

use yukioshi_agent_protocol::AGENT_MARK_ENV;

use super::unix::Marked;

/// Processes whose environment holds exactly `AGENT_MARK_ENV=token` for one of `tokens`, each with
/// its start time. Processes that cannot be read (other users, or gone already) do not count.
pub(super) fn marked_pids(tokens: &[&str]) -> Vec<Marked> {
    let needles = needles(tokens);
    // /proc is always there on Linux; without it there is nothing to scan.
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|pid| {
            let environ = environ(pid)?;
            if !has_needle(&environ, &needles) {
                return None;
            }
            Some(Marked { pid, started: started_at(pid)? })
        })
        .collect()
}

/// Whether the process still carries one of `tokens` in its environment.
pub(super) fn carries_mark(pid: i32, tokens: &[&str]) -> bool {
    let needles = needles(tokens);
    environ(pid).is_some_and(|environ| has_needle(&environ, &needles))
}

fn needles(tokens: &[&str]) -> Vec<Vec<u8>> {
    tokens.iter().map(|token| format!("{AGENT_MARK_ENV}={token}").into_bytes()).collect()
}

fn has_needle(environ: &[u8], needles: &[Vec<u8>]) -> bool {
    environ
        .split(|byte| *byte == 0)
        .any(|var| needles.iter().any(|needle| var == needle.as_slice()))
}

/// NUL-separated `KEY=value` entries.
fn environ(pid: i32) -> Option<Vec<u8>> {
    std::fs::read(format!("/proc/{pid}/environ")).ok().filter(|env| !env.is_empty())
}

/// The processes of the process group `group`, read from /proc. A process that ends meanwhile is
/// skipped, as it is not there any more.
pub(super) fn group_members(group: i32) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| process_group(*pid) == Some(group))
        .collect()
}

/// The process group of a process, from field 5 of its stat line.
fn process_group(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the command name: state, parent, then the process group.
    let after_name = stat.rsplit_once(')')?.1;
    after_name.split_whitespace().nth(2)?.parse().ok()
}

/// The start time of the process, in clock ticks since boot. Reused process ids get a new one.
pub(crate) fn started_at(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may hold spaces; field 3 (the state) comes right after.
    let after_name = stat.rsplit_once(')')?.1;
    after_name.split_whitespace().nth(19)?.parse().ok()
}

/// A hold on one process. With a pidfd the process cannot be replaced by another one with the same id
/// while the hold lasts, so a check made after the hold is about the process that is signalled.
pub(super) struct Held {
    pid: i32,
    pidfd: Option<OwnedFd>,
}

impl Held {
    /// Holds the process with `pid` as it is now; `None` when no such process exists.
    pub(super) fn open(pid: i32) -> Option<Held> {
        // SAFETY: pidfd_open takes a pid and flags, and returns a new descriptor or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if let Ok(fd @ 0..) = i32::try_from(fd) {
            // SAFETY: the descriptor is new, and nothing else owns it.
            let pidfd = unsafe { OwnedFd::from_raw_fd(fd) };
            return Some(Held { pid, pidfd: Some(pidfd) });
        }
        match io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => None,
            // Kernels before 5.3 have no pidfd. The caller then checks just before the signal.
            _ => Some(Held { pid, pidfd: None }),
        }
    }

    pub(super) fn send(&self, signal: i32) {
        match &self.pidfd {
            // SAFETY: the descriptor is open, and a null siginfo makes the kernel build one.
            Some(pidfd) => unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    pidfd.as_raw_fd(),
                    signal,
                    ptr::null::<libc::c_void>(),
                    0,
                );
            },
            // SAFETY: kill takes a plain pid and signal; a gone process makes it fail, which is fine.
            None => unsafe {
                libc::kill(self.pid, signal);
            },
        }
    }
}

/// Asks the kernel to end the child when the backend dies. The signal follows the
/// thread that started the child, so it fires when that thread ends. The parent
/// check covers a backend that died before the call ran.
pub(super) fn die_with_parent(cmd: &mut Command) {
    let backend = std::process::id() as libc::pid_t;
    // SAFETY: the closure runs between fork and exec and makes only system calls.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != backend {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}
