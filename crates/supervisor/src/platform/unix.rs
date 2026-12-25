// Adapted from herdr-core (https://github.com/ogulcancelik/herdr, Apache-2.0),
// crates/herdr-core/src/platform/unix.rs (`exec_group`, `ExecGroup`, `exited`)
// and crates/herdr-core/src/sweep.rs (the signal steps), at commit b7a5ad18f4c9.
// Changed: one group per child, a closing step so no signal reaches a reaped
// group id, and marked processes are signalled with the group.

use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::process::{Child, Command};
use yukioshi_agent_protocol::ExitInfo;

use super::TREE_GRACE;
#[cfg(target_os = "linux")]
use super::linux::marked_pids;
#[cfg(target_os = "macos")]
use super::macos::marked_pids;

/// The process group of one child, and the mark of its tree.
#[derive(Clone)]
pub(crate) struct Group {
    leader: i32,
    token: String,
    /// False once the child is about to be reaped: from then on its group id may be reused.
    open: Arc<Mutex<bool>>,
}

impl Group {
    pub(crate) fn new(child: &Child, token: &str) -> io::Result<Group> {
        let pid = child.id().ok_or_else(|| io::Error::other("the child has no process id"))?;
        let leader = i32::try_from(pid).map_err(io::Error::other)?;
        Ok(Group { leader, token: token.to_owned(), open: Arc::new(Mutex::new(true)) })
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
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }

    fn send(&self, signal: i32) {
        {
            let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            if *open {
                signal_pid(-self.leader, signal);
            }
        }
        // Processes that left the group still carry the mark, so they are ended too.
        for pid in marked_pids(&self.token) {
            signal_pid(pid, signal);
        }
    }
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

/// Ends the marked processes of a leftover tree: SIGTERM, a grace period, then SIGKILL.
pub(crate) fn end_marked(token: &str) {
    signal_all(&marked_pids(token), libc::SIGTERM);
    std::thread::sleep(TREE_GRACE);
    signal_all(&marked_pids(token), libc::SIGKILL);
}

fn signal_all(pids: &[i32], signal: i32) {
    for &pid in pids {
        signal_pid(pid, signal);
    }
}

/// A process that already ended makes kill fail, which is the normal case here.
fn signal_pid(pid: i32, signal: i32) {
    let _ = unsafe { libc::kill(pid, signal) };
}
