//! Who is calling: its process id, and whether an agent's process started it.
//!
//! A caller counts as an agent's child when it carries the mark, or when one of its parents does.
//! When that cannot be read, the caller counts as a child: a wrong "child" only refuses a job,
//! while a wrong "not a child" would let an agent start jobs.

use yukioshi_agent_protocol::{AGENT_MARK_ENV, Peer};

use crate::platform;

/// How many parents are read. Real chains are a few steps long.
const MAX_DEPTH: usize = 64;

/// The backend's own identity, passed in so that tests can use another one.
pub(crate) struct Backend {
    pub pid: u32,
    pub uid: Option<u32>,
    pub started: Option<u64>,
}

impl Backend {
    pub(crate) fn current() -> Self {
        let pid = std::process::id();
        Self { pid, uid: own_uid(), started: platform::status(pid).map(|status| status.started) }
    }
}

#[cfg(unix)]
fn own_uid() -> Option<u32> {
    Some(crate::platform::unix::effective_uid())
}

#[cfg(not(unix))]
fn own_uid() -> Option<u32> {
    None
}

/// The caller behind `pid`, with its mark worked out now.
pub(crate) fn caller(pid: Option<u32>) -> Peer {
    Peer { pid, is_agent_child: is_agent_child(pid, &Backend::current()) }
}

/// The process that started this backend, for the stdio endpoint.
pub(crate) fn launcher() -> Peer {
    caller(platform::status(std::process::id()).map(|status| status.ppid))
}

fn started_before(info: &platform::Status, backend: &Backend) -> bool {
    matches!((Some(info.started), backend.started), (Some(child), Some(backend)) if child < backend)
}

pub(crate) fn is_agent_child(pid: Option<u32>, backend: &Backend) -> bool {
    let Some(pid) = pid else {
        return true;
    };
    if pid == backend.pid {
        return true;
    }
    let Some(mut info) = platform::status(pid) else {
        return true;
    };
    let mut current = pid;
    for _ in 0..MAX_DEPTH {
        match platform::environ_has(current, AGENT_MARK_ENV) {
            Some(true) => return true,
            Some(false) => {}
            // An unknown environment may hide the mark. The caller itself, or a process of this user
            // that started after the backend, may be ours. Older processes and other users' cannot
            // be children of this backend, so the walk goes on past them.
            None if current == pid
                || (Some(info.uid) == backend.uid && !started_before(&info, backend)) =>
            {
                return true;
            }
            None => {}
        }
        let parent = info.ppid;
        // The top of the chain: init or the kernel. Nothing above it was started by us.
        if parent <= 1 {
            return false;
        }
        if parent == backend.pid {
            return true;
        }
        // A parent that is gone cannot be checked, but its child is not one of ours either.
        let Some(next) = platform::status(parent) else {
            return false;
        };
        current = parent;
        info = next;
    }
    true
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    /// A backend id that no process has, so that the spawned children are not its children.
    fn other_backend() -> Backend {
        let own = platform::status(std::process::id());
        Backend {
            pid: u32::MAX - 1,
            uid: own.map(|status| status.uid),
            started: own.map(|status| status.started),
        }
    }

    fn spawn_sleep(mark: bool) -> std::process::Child {
        let mut command = Command::new("sleep");
        command.arg("30").stdin(Stdio::null()).stdout(Stdio::null());
        if mark {
            command.env(AGENT_MARK_ENV, "1");
        }
        command.spawn().expect("sleep starts")
    }

    #[test]
    fn marked_process_is_an_agent_child() {
        let mut child = spawn_sleep(true);
        let answer = is_agent_child(Some(child.id()), &other_backend());
        child.kill().expect("child stops");
        child.wait().expect("child is reaped");
        assert!(answer);
    }

    #[test]
    fn unmarked_process_is_not_an_agent_child() {
        let mut child = spawn_sleep(false);
        let answer = is_agent_child(Some(child.id()), &other_backend());
        child.kill().expect("child stops");
        child.wait().expect("child is reaped");
        assert!(!answer);
    }

    #[test]
    fn unmarked_process_with_marked_parent_is_an_agent_child() {
        // The shell starts sleep without the mark, and the shell itself carries it.
        let mut shell = Command::new("/bin/sh")
            .args(["-c", "env -u YUKIOSHI_AGENT_MARK sleep 30 & echo $!; wait"])
            .env(AGENT_MARK_ENV, "1")
            .stdout(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()
            .expect("shell starts");
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(shell.stdout.take().expect("piped")),
            &mut line,
        )
        .expect("shell prints the pid");
        let grandchild: u32 = line.trim().parse().expect("pid is a number");
        let answer = is_agent_child(Some(grandchild), &other_backend());
        Command::new("kill").arg(grandchild.to_string()).status().expect("kill runs");
        shell.kill().expect("shell stops");
        shell.wait().expect("shell is reaped");
        assert!(answer);
    }

    #[test]
    fn unknown_caller_is_an_agent_child() {
        assert!(is_agent_child(None, &other_backend()));
        assert!(is_agent_child(Some(u32::MAX - 2), &other_backend()));
    }
}
