//! Who is calling: its process id, and whether an agent's process started it.
//!
//! A caller counts as an agent's child when the supervisor's membership check finds it, or when
//! the mark is found in its environment or in that of one of its parents. Where the environment
//! cannot be read (Windows), the membership check is the only evidence, so without it every
//! caller counts as a child. When a check fails, the caller counts as a child: a wrong "child"
//! only refuses a job, while a wrong "not a child" would let an agent start jobs.

use yukioshi_agent_protocol::{AGENT_MARK_ENV, Membership, Peer, ProcessId};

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
pub(crate) fn caller(pid: Option<u32>, members: Option<&dyn Membership>) -> Peer {
    Peer { pid, is_agent_child: is_agent_child(pid, &Backend::current(), members) }
}

/// The process that started this backend, for the stdio endpoint.
pub(crate) fn launcher(members: Option<&dyn Membership>) -> Peer {
    caller(platform::status(std::process::id()).map(|status| status.ppid), members)
}

pub(crate) fn is_agent_child(
    pid: Option<u32>,
    backend: &Backend,
    members: Option<&dyn Membership>,
) -> bool {
    let Some(pid) = pid else {
        return true;
    };
    if pid == backend.pid {
        return true;
    }
    // Without the membership check, a system that cannot read marks has no evidence at all.
    if members.is_none() && !platform::MARKS_READABLE {
        return true;
    }
    let Some(mut info) = platform::status(pid) else {
        return true;
    };
    let mut current = pid;
    for depth in 0..MAX_DEPTH {
        if judge(current, depth == 0, &info, backend, members) {
            return true;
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
        // A parent that started after its child is a process id that was used again.
        if next.started > info.started {
            return false;
        }
        current = parent;
        info = next;
    }
    true
}

/// Whether one process of the chain is an agent's child, by the membership check or its mark. The
/// answer is kept only if the process still has the start time it had when it was read: a reused
/// process id is never answered for.
fn judge(
    pid: u32,
    is_caller: bool,
    info: &platform::Status,
    backend: &Backend,
    members: Option<&dyn Membership>,
) -> bool {
    if let Some(members) = members {
        match members.contains(ProcessId { pid, started: info.started }) {
            Ok(true) | Err(_) => return true,
            Ok(false) => {}
        }
    }
    if platform::MARKS_READABLE {
        match platform::environ_has(pid, AGENT_MARK_ENV) {
            Some(true) => return true,
            Some(false) => {}
            // An unknown environment may hide the mark. The caller itself, or a process of this user
            // that started after the backend, may be ours. Older processes and other users' cannot
            // be children of this backend, so the walk goes on past them.
            None if is_caller
                || (Some(info.uid) == backend.uid && !started_before(info, backend)) =>
            {
                return true;
            }
            None => {}
        }
    }
    platform::status(pid).map(|status| status.started) != Some(info.started)
}

fn started_before(info: &platform::Status, backend: &Backend) -> bool {
    matches!((Some(info.started), backend.started), (Some(child), Some(backend)) if child < backend)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{self, BufRead, BufReader, Read},
        process::{Command, Stdio},
    };

    use super::*;

    const ROLE: &str = "YUKIOSHI_PEER_ROLE";
    const MARKER: &str = "YUKIOSHI_PID ";

    /// Runs in a child started by these tests, and does nothing in a normal test run. It prints its
    /// process id, starts a leaf when the role is `tree`, then waits until its stdin is closed.
    /// The leaf is not waited for on purpose: it ends with this process, when stdin is closed.
    #[test]
    #[allow(clippy::zombie_processes)]
    fn helper_process() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        println!("{MARKER}{}", std::process::id());
        if role == "tree" {
            // The leaf keeps the stdin and stdout of this process, and has no mark.
            Command::new(std::env::current_exe().expect("test binary path"))
                .args(["--exact", "peer::tests::helper_process", "--nocapture", "--test-threads=1"])
                .env(ROLE, "leaf")
                .env_remove(AGENT_MARK_ENV)
                .spawn()
                .expect("leaf starts");
        }
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    /// A membership check with a fixed answer for each process id.
    enum Members {
        Only(Vec<u32>),
        Broken,
    }

    impl Membership for Members {
        fn contains(&self, process: ProcessId) -> io::Result<bool> {
            match self {
                Members::Only(pids) => Ok(pids.contains(&process.pid)),
                Members::Broken => Err(io::Error::other("the check is broken")),
            }
        }
    }

    /// A backend id that no process has, so that the spawned children are not its children.
    fn other_backend() -> Backend {
        let own = platform::status(std::process::id());
        Backend { pid: u32::MAX - 1, uid: own_uid(), started: own.map(|status| status.started) }
    }

    /// A tree of helper processes: the first one is the tree, the second is its leaf. The tree
    /// keeps the mark only when `marked`. Closing the stdin of the tree ends both.
    struct Tree {
        child: std::process::Child,
        tree: u32,
        leaf: u32,
    }

    impl Tree {
        fn start(marked: bool) -> Tree {
            let mut command = Command::new(std::env::current_exe().expect("test binary path"));
            command
                .args(["--exact", "peer::tests::helper_process", "--nocapture", "--test-threads=1"])
                .env(ROLE, "tree")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if marked {
                command.env(AGENT_MARK_ENV, "1");
            } else {
                command.env_remove(AGENT_MARK_ENV);
            }
            let mut child = command.spawn().expect("tree starts");
            let mut lines = BufReader::new(child.stdout.take().expect("piped"));
            let tree = read_pid(&mut lines);
            let leaf = read_pid(&mut lines);
            Tree { child, tree, leaf }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            drop(self.child.stdin.take());
            let _ = self.child.wait();
        }
    }

    /// Reads output until the next marker line, and returns its process id.
    fn read_pid(lines: &mut impl BufRead) -> u32 {
        let mut line = String::new();
        loop {
            line.clear();
            assert!(lines.read_line(&mut line).expect("output is readable") > 0, "a marker line");
            if let Some(found) = line.find(MARKER) {
                return line[found + MARKER.len()..].trim().parse().expect("a process id");
            }
        }
    }

    #[test]
    fn unknown_caller_is_a_child() {
        assert!(is_agent_child(None, &other_backend(), Some(&Members::Only(vec![]))));
        assert!(is_agent_child(Some(u32::MAX - 2), &other_backend(), None));
    }

    #[test]
    fn backend_itself_is_a_child() {
        let backend = Backend { pid: std::process::id(), uid: None, started: None };
        assert!(is_agent_child(Some(std::process::id()), &backend, Some(&Members::Only(vec![]))));
    }

    #[test]
    fn failed_check_is_a_child() {
        let tree = Tree::start(false);
        assert!(is_agent_child(Some(tree.leaf), &other_backend(), Some(&Members::Broken)));
    }

    #[test]
    fn member_is_a_child() {
        let tree = Tree::start(false);
        let members = Members::Only(vec![tree.leaf]);
        assert!(is_agent_child(Some(tree.leaf), &other_backend(), Some(&members)));
    }

    #[test]
    fn process_outside_the_check_is_not_a_child() {
        let tree = Tree::start(false);
        let members = Members::Only(vec![]);
        assert!(!is_agent_child(Some(tree.leaf), &other_backend(), Some(&members)));
    }

    #[test]
    fn child_of_a_member_is_a_child() {
        let tree = Tree::start(false);
        let members = Members::Only(vec![tree.tree]);
        assert!(is_agent_child(Some(tree.leaf), &other_backend(), Some(&members)));
    }

    #[cfg(not(windows))]
    #[test]
    fn marked_parent_is_a_child_without_the_check() {
        let tree = Tree::start(true);
        let members = Members::Only(vec![]);
        assert!(is_agent_child(Some(tree.leaf), &other_backend(), Some(&members)));
    }

    #[cfg(not(windows))]
    #[test]
    fn unmarked_chain_is_not_a_child_without_the_check() {
        let tree = Tree::start(false);
        let members = Members::Only(vec![]);
        assert!(!is_agent_child(Some(tree.leaf), &other_backend(), Some(&members)));
    }
}
