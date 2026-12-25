// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/platform/unix.rs (`exec_group`, `ExecGroup`, `exited`)
// and crates/herdr-core/src/sweep.rs (the signal steps), at commit b7a5ad18f4c9.
// Changed: one group per child, a closing step so no signal reaches a reaped
// group id, and marked processes are signalled with the group.

use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::net::unix::pipe::{Receiver, Sender};
use tokio::process::{Child, Command};
use yukioshi_agent_protocol::{ExitInfo, ProcessId};

use super::TREE_GRACE;
#[cfg(target_os = "linux")]
use super::linux::marked_pids;
#[cfg(target_os = "macos")]
use super::macos::marked_pids;
use crate::child::ChildPipe;
use crate::registry::{Live, enroll};

/// The fds the child sees for its extra pipe: input to read, and answers to write.
const CHILD_INPUT_FD: RawFd = 3;
const CHILD_ANSWER_FD: RawFd = 4;
/// Copies of the child ends are taken from this number up. A copy is never 3 or 4, so an
/// original that is 3 or 4 cannot be overwritten before it is copied.
const COPY_FROM_FD: RawFd = 5;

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
        for pid in marked_pids(&self.token) {
            signal_pid(pid, signal);
        }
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

/// Gives the child a second pipe on fd 3 and fd 4. The child ends are mapped onto those fds after
/// the fork, so they are only inherited by this child. The backend keeps the other ends, and
/// closes its copies of the child ends when `cmd` is dropped, so the pipe ends with the child.
pub(crate) fn attach_extra_pipe(cmd: &mut Command) -> io::Result<ChildPipe> {
    // The pipes are close-on-exec, so no other child inherits an end of them.
    let (input, to_child) = std::io::pipe()?;
    let (from_child, answers) = std::io::pipe()?;
    let input = OwnedFd::from(input);
    let answers = OwnedFd::from(answers);
    // SAFETY: the closure makes only fcntl and dup2 calls, which are safe between fork and exec.
    unsafe {
        cmd.pre_exec(move || map_extra_pipe(input.as_raw_fd(), answers.as_raw_fd()));
    }
    Ok(ChildPipe {
        to_child: Box::new(Sender::from_owned_fd(OwnedFd::from(to_child))?),
        from_child: Box::new(Receiver::from_owned_fd(OwnedFd::from(from_child))?),
    })
}

/// Runs in the child after the fork. Both copies are taken before either target is written,
/// so the originals may be 3 or 4 themselves.
fn map_extra_pipe(input: RawFd, answers: RawFd) -> io::Result<()> {
    let input_copy = copy_above_standard_fds(input)?;
    let answers_copy = copy_above_standard_fds(answers)?;
    move_onto(input_copy, CHILD_INPUT_FD)?;
    move_onto(answers_copy, CHILD_ANSWER_FD)
}

fn copy_above_standard_fds(fd: RawFd) -> io::Result<RawFd> {
    // SAFETY: F_DUPFD_CLOEXEC only adds a descriptor to this process.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, COPY_FROM_FD) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(copy)
}

/// dup2 clears close-on-exec on the target, so the child keeps the fd after exec.
fn move_onto(from: RawFd, to: RawFd) -> io::Result<()> {
    // SAFETY: dup2 only changes the descriptor table of this process.
    if unsafe { libc::dup2(from, to) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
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
