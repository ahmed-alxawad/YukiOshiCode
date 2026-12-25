// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/platform/unix.rs (`exec_group`, `ExecGroup`, `exited`)
// and crates/herdr-core/src/sweep.rs (the signal steps), at commit b7a5ad18f4c9.
// Changed: one group per child, a closing step so no signal reaches a reaped
// group id, and marked processes are signalled with the group.

use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::process::{Child, Command};
use yukioshi_agent_protocol::{ExitInfo, ProcessId};

use super::TREE_GRACE;
#[cfg(target_os = "linux")]
use super::linux::{Held, carries_mark, marked_pids, started_at};
#[cfg(target_os = "macos")]
use super::macos::{Held, carries_mark, marked_pids, started_at};
use crate::registry::{Live, enroll};

/// A process that carried a mark when it was scanned, and its start time then.
pub(super) struct Marked {
    pub(super) pid: i32,
    pub(super) started: u64,
}

/// What the membership check reads from a group: its leader, and whether it may still be
/// signalled. It lives as long as the group, so a registry entry ends with the group.
pub(crate) struct Handle {
    leader: i32,
    /// False once the child is about to be reaped: from then on its group id may be reused.
    open: Mutex<bool>,
}

impl Handle {
    fn is_open(&self) -> bool {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The process group of one child, and the mark of its tree.
#[derive(Clone)]
pub(crate) struct Group {
    token: String,
    handle: Arc<Handle>,
}

impl Group {
    pub(crate) fn new(child: &Child, token: &str, live: &mut Live) -> io::Result<Group> {
        let pid = child.id().ok_or_else(|| io::Error::other("the child has no process id"))?;
        let leader = i32::try_from(pid).map_err(io::Error::other)?;
        let handle = Arc::new(Handle { leader, open: Mutex::new(true) });
        enroll(live, &handle);
        Ok(Group { token: token.to_owned(), handle })
    }

    /// Asks the whole tree to end (SIGTERM).
    pub(crate) fn signal_polite(&self) {
        self.send(libc::SIGTERM);
    }

    /// Ends the whole tree (SIGKILL).
    pub(crate) fn force(&self) {
        self.send(libc::SIGKILL);
    }

    /// Called right before the child is reaped; no signal reaches the group after this.
    pub(crate) fn close(&self) {
        *self.handle.open.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }

    fn send(&self, signal: i32) {
        {
            let open = self.handle.open.lock().unwrap_or_else(PoisonError::into_inner);
            if *open {
                signal_pid(-self.handle.leader, signal);
            }
        }
        // Processes that left the group still carry the mark, so they are ended too.
        let token = [self.token.as_str()];
        signal_all(&marked_pids(&token), &token, signal);
    }
}

/// Whether the process is in the group of one of the open `groups`. The group id is read once
/// for all of them. A process in a group that is still open cannot have another group id, so no
/// start time is needed here.
pub(crate) fn any_member(groups: &[Arc<Handle>], process: ProcessId) -> io::Result<bool> {
    let open: Vec<i32> = groups.iter().filter(|group| group.is_open()).map(|g| g.leader).collect();
    if open.is_empty() {
        return Ok(false);
    }
    let pid = i32::try_from(process.pid).map_err(io::Error::other)?;
    // SAFETY: getpgid takes a plain process id and only reads the kernel's table.
    let group = unsafe { libc::getpgid(pid) };
    if group < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(open.contains(&group))
}

/// The child leads a new process group, so everything it starts stays in it.
pub(crate) fn configure(cmd: &mut Command) {
    cmd.process_group(0);
    #[cfg(target_os = "linux")]
    super::linux::die_with_parent(cmd);
}

/// Returns once the child has exited, without reaping it: until it is reaped its
/// pid, and so its group id, cannot go to another process.
pub(crate) async fn exited(child: &mut Child) {
    let Some(pid) = child.id() else { return };
    let Ok(pid) = i32::try_from(pid) else { return };
    let _ = tokio::task::spawn_blocking(move || wait_without_reaping(pid)).await;
}

fn wait_without_reaping(pid: i32) {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let waited = unsafe {
            libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        if waited == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
}

pub(crate) fn exit_info(status: &ExitStatus) -> ExitInfo {
    ExitInfo { code: status.code(), signal: status.signal() }
}

/// Ends the marked processes of leftover trees: SIGTERM, one grace period for all of them, then
/// SIGKILL.
pub(crate) fn end_marked(tokens: &[&str]) {
    signal_all(&marked_pids(tokens), tokens, libc::SIGTERM);
    std::thread::sleep(TREE_GRACE);
    signal_all(&marked_pids(tokens), tokens, libc::SIGKILL);
}

fn signal_all(marked: &[Marked], tokens: &[&str], signal: i32) {
    for process in marked {
        signal_marked(process, tokens, signal);
    }
}

/// Signals a marked process only if it is still the one that was scanned and still carries one of
/// `tokens`. The hold comes first: with a pidfd the id then cannot be reused before the signal.
fn signal_marked(process: &Marked, tokens: &[&str], signal: i32) {
    let Some(held) = Held::open(process.pid) else { return };
    if started_at(process.pid) != Some(process.started) || !carries_mark(process.pid, tokens) {
        return;
    }
    held.send(signal);
}

/// A process that already ended makes kill fail, which is the normal case here.
fn signal_pid(pid: i32, signal: i32) {
    let _ = unsafe { libc::kill(pid, signal) };
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    use yukioshi_agent_protocol::AGENT_MARK_ENV;

    use super::*;

    #[test]
    fn a_marked_process_with_another_start_time_is_not_signalled() {
        let token = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
        let mut child =
            Command::new("sleep").arg("600").env(AGENT_MARK_ENV, token).spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let scanned = marked_pids(&[token])
            .into_iter()
            .find(|process| process.pid == pid)
            .expect("the marked process is found");
        // The same id, as if it had been reused: its start time is not the one that was scanned.
        let reused = Marked { pid, started: scanned.started + 1 };

        signal_marked(&reused, &[token], libc::SIGKILL);

        assert!(
            child.try_wait().unwrap().is_none(),
            "a process with another start time was signalled"
        );
        signal_marked(&scanned, &[token], libc::SIGKILL);
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
}
