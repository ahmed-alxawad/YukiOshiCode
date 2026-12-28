//! A small process beside one child that ends the child's tree when the backend dies. macOS has
//! nothing like Linux's pid namespace and parent-death signal, which bubblewrap uses there, so
//! without it the agent runs on unsupervised until the next start.
//!
//! The watcher holds the read end of a pipe whose only writer is the backend. The pipe ends when
//! the backend dies, however it dies. A byte on it says that the child has ended normally.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitCode, Stdio};

use crate::platform;

/// The first argument that turns the backend's program into the watcher of one child.
pub const WATCH_ARG: &str = "--end-with-backend";

/// A running watcher. Dropping it without `child_ended` closes the pipe, which ends the tree.
pub(crate) struct Watcher(Child);

impl Watcher {
    /// Starts `program` to watch the tree of the child `leader` that is marked with `token`.
    pub(crate) fn start(program: &Path, token: &str, leader: u32) -> io::Result<Watcher> {
        let mut command = Command::new(program);
        command
            .args([WATCH_ARG, token, &leader.to_string()])
            // No mark of its own, so that it is never ended as part of a tree.
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // A signal to the backend's group must not take the watcher with it.
            .process_group(0);
        // It must hold nothing of the backend, such as the lock of the store.
        platform::close_inherited(&mut command, 3);
        command.spawn().map(Watcher)
    }

    /// Tells the watcher that the tree is gone, and waits for it to end.
    pub(crate) fn child_ended(mut self) {
        if let Some(mut pipe) = self.0.stdin.take() {
            let _ = pipe.write_all(b"\n");
        }
        let _ = self.0.wait();
    }
}

/// The watcher itself: `args` are those after the program's name, starting with `WATCH_ARG`.
/// `None` when they are not a call of the watcher.
pub fn run_watcher(args: &[OsString]) -> Option<ExitCode> {
    let [flag, token, leader] = args else { return None };
    if flag != WATCH_ARG {
        return None;
    }
    let (Some(token), Some(leader)) = (token.to_str(), leader.to_str()) else {
        return Some(ExitCode::from(2));
    };
    // A group id of 0 or 1 would reach far more than one child.
    let Some(leader) = leader.parse::<i32>().ok().filter(|leader| *leader > 1) else {
        return Some(ExitCode::from(2));
    };
    // Read now, while the leader is surely the child: later the id could be another process's.
    let started = platform::started_at(leader);
    if backend_died(io::stdin().lock()) {
        platform::end_tree(token, leader, started);
    }
    Some(ExitCode::SUCCESS)
}

/// True when the pipe ends without the byte that says the child ended.
fn backend_died(mut pipe: impl Read) -> bool {
    let mut byte = [0u8];
    loop {
        match pipe.read(&mut byte) {
            Ok(0) => return true,
            Ok(_) => return false,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // A pipe that cannot be read says nothing about the backend.
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pipe_that_ends_without_a_byte_means_a_dead_backend() {
        assert!(backend_died(io::empty()));
        assert!(!backend_died(&b"\n"[..]));
    }

    #[test]
    fn a_group_that_is_not_one_child_is_refused() {
        for leader in ["0", "1", "-5", "x"] {
            let args = [WATCH_ARG, "00", leader].map(OsString::from);
            assert_eq!(run_watcher(&args), Some(ExitCode::from(2)), "{leader}");
        }
        assert_eq!(run_watcher(&["--version".into()]), None);
    }
}
