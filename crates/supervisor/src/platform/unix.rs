// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/platform/unix.rs (`exec_group`, `ExecGroup`, `exited`)
// and crates/herdr-core/src/sweep.rs (the signal steps), at commit b7a5ad18f4c9.
// Changed: one group per child, a closing step so no signal reaches a reaped
// group id, and marked processes are signalled with the group.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::net::unix::pipe::{Receiver, Sender};
use tokio::process::{Child, Command};
use yukioshi_agent_protocol::{ExitInfo, ProcessId, ProcessSpec};

#[cfg(target_os = "linux")]
use super::linux::{Held, carries_mark, marked_pids, started_at};
#[cfg(target_os = "macos")]
use super::macos::{Held, carries_mark, marked_pids, started_at};
use super::{Spawned, TREE_GRACE, fill_pipe_names};
use crate::child::ChildPipe;
use crate::env::child_env;
use crate::registry::{Live, Registry, enroll};

/// The child process as the supervisor holds it.
pub(crate) type Process = Child;

/// The fds the child sees for its extra pipe: input to read, and answers to write.
const CHILD_INPUT_FD: RawFd = 3;
const CHILD_ANSWER_FD: RawFd = 4;
/// Copies of the child ends are taken from this number up. A copy is never 3 or 4, so an
/// original that is 3 or 4 cannot be overwritten before it is copied.
const COPY_FROM_FD: RawFd = 5;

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
    /// True when the leader is a monitor (bubblewrap's pid namespace) that does not pass signals on.
    /// A polite signal then goes to the tree below it, and the monitor ends with the agent, so the
    /// exit status is the agent's own.
    monitored: bool,
}

impl Group {
    pub(crate) fn new(
        child: &Child,
        token: &str,
        live: &mut Live,
        monitored: bool,
    ) -> io::Result<Group> {
        let pid = child.id().ok_or_else(|| io::Error::other("the child has no process id"))?;
        let leader = i32::try_from(pid).map_err(io::Error::other)?;
        let handle = Arc::new(Handle { leader, open: Mutex::new(true) });
        enroll(live, &handle);
        Ok(Group { token: token.to_owned(), handle, monitored })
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
        let leader = self.handle.leader;
        let past_monitor = self.monitored && signal == libc::SIGTERM;
        {
            let open = self.handle.open.lock().unwrap_or_else(PoisonError::into_inner);
            if *open {
                if past_monitor {
                    signal_group_but_leader(leader);
                } else {
                    signal_pid(-leader, signal);
                }
            }
        }
        // Processes that left the group still carry the mark, so they are ended too.
        let token = [self.token.as_str()];
        for process in marked_pids(&token) {
            if !(past_monitor && process.pid == leader) {
                signal_marked(&process, &token, signal);
            }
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
fn configure(cmd: &mut Command, first_closed: RawFd) {
    cmd.process_group(0);
    close_inherited(cmd.as_std_mut(), first_closed);
    #[cfg(target_os = "linux")]
    super::linux::die_with_parent(cmd);
}

/// Marks, in the child before it runs the program, every descriptor from `first` up (3, or 5 when
/// the child has its extra pipe on 3 and 4) to be closed by the exec. The backend may hold one the
/// child must not have (a file, a socket, a log) without close-on-exec, and the program would inherit
/// it. They are not closed here: the pipe on which the start reports a failed exec is one of them.
/// Descriptors 0, 1 and 2 are the child's stdio, set up before this runs.
pub(crate) fn close_inherited(cmd: &mut std::process::Command, first: RawFd) {
    // SAFETY: the closure runs between fork and exec and makes only system calls.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(cmd, move || {
            #[cfg(target_os = "linux")]
            {
                // One system call. Older kernels refuse the flag, and the loop below does the same.
                let flags = libc::CLOSE_RANGE_CLOEXEC;
                if libc::syscall(libc::SYS_close_range, first as u32, u32::MAX, flags) == 0 {
                    return Ok(());
                }
            }
            let max = libc::sysconf(libc::_SC_OPEN_MAX).clamp(first.into(), 65_536) as libc::c_int;
            for fd in first..max {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
}

/// Gives the child a second pipe on fd 3 and fd 4. The child ends are mapped onto those fds after
/// the fork, so they are only inherited by this child. The backend keeps the other ends, and
/// closes its copies of the child ends when `cmd` is dropped, so the pipe ends with the child.
fn attach_extra_pipe(cmd: &mut Command) -> io::Result<ChildPipe> {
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

/// Starts the program of `spec` in its own process group, with the extra pipe on fd 3 and 4 when
/// `extra_pipe` is set. The registry is locked from before the spawn until the group is in it, so a
/// membership check cannot miss a child that already runs.
pub(crate) fn spawn(
    spec: &ProcessSpec,
    token: &str,
    registry: &Registry,
    monitored: bool,
    extra_pipe: bool,
) -> io::Result<Spawned> {
    let spec = if extra_pipe { fill_pipe_names(spec, "3", "4") } else { spec.clone() };
    let env: BTreeMap<String, String> = child_env(&spec, token);
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(env)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // The pipe is mapped onto 3 and 4 before the other descriptors are closed, so the closing
    // step, which then starts above 4, cannot take away the originals.
    let extra = if extra_pipe { Some(attach_extra_pipe(&mut cmd)?) } else { None };
    configure(&mut cmd, if extra_pipe { COPY_FROM_FD } else { CHILD_INPUT_FD });

    let mut live = registry.lock();
    let mut child = cmd.spawn()?;
    let group = match Group::new(&child, token, &mut live, monitored) {
        Ok(group) => group,
        Err(error) => {
            // Never run uncontained: a child that cannot be grouped is ended at once.
            let _ = child.start_kill();
            return Err(error);
        }
    };
    drop(live);
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        group.force();
        let _ = child.start_kill();
        return Err(io::Error::other("a pipe of the new child is missing"));
    };
    let pid = child.id();
    Ok(Spawned {
        child,
        group,
        pid,
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        extra,
    })
}

/// Waits for the child to end and returns its status. Only called after `exited`.
pub(crate) async fn reap(child: &mut Process) -> io::Result<ExitStatus> {
    child.wait().await
}

/// Returns once the child has exited, without reaping it: until it is reaped its
/// pid, and so its group id, cannot go to another process.
pub(crate) async fn exited(child: &mut Process) {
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

/// Ends the tree of one child whose backend died: its marked processes, and its group when that is
/// provably still the child's: the leader is the one seen at `started`, or a marked process is in
/// it. The group also holds processes that show no mark (macOS hides the environment of some system
/// programs). Without that proof the group id may be another program's, and it is left alone.
pub(crate) fn end_tree(token: &str, leader: i32, started: Option<u64>) {
    let tokens = [token];
    // SAFETY: getpgid only reads the kernel's table.
    let in_group = |process: &Marked| unsafe { libc::getpgid(process.pid) } == leader;
    // Proved once: a group that keeps a member keeps its id, so it holds through the grace time.
    let group_is_ours = (started.is_some() && started_at(leader) == started)
        || marked_pids(&tokens).iter().any(in_group);
    let end = |signal| {
        if group_is_ours {
            signal_pid(-leader, signal);
        }
        signal_all(&marked_pids(&tokens), &tokens, signal);
    };
    end(libc::SIGTERM);
    std::thread::sleep(TREE_GRACE);
    end(libc::SIGKILL);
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

/// Sends SIGTERM to every member of the group except its leader, the monitor.
#[cfg(target_os = "linux")]
fn signal_group_but_leader(leader: i32) {
    for pid in super::linux::group_members(leader).into_iter().filter(|pid| *pid != leader) {
        signal_pid(pid, libc::SIGTERM);
    }
}

#[cfg(not(target_os = "linux"))]
fn signal_group_but_leader(leader: i32) {
    signal_pid(-leader, libc::SIGTERM);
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
