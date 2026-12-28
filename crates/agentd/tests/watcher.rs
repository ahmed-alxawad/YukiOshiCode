//! The hidden watcher mode of the backend's program, which ends a job's tree on macOS when the
//! backend dies. The mode works on any Unix, so it is tested here on real processes.
#![cfg(unix)]

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use yukioshi_agent_protocol::AGENT_MARK_ENV;
use yukioshi_agent_supervisor::WATCH_ARG;

/// A process that is ended when the test ends, whatever its outcome.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sleep(group: i32, mark: Option<&str>) -> Ended {
    let mut command = Command::new("sleep");
    command.arg("600").env_clear().process_group(group);
    if let Some(token) = mark {
        command.env(AGENT_MARK_ENV, token);
    }
    Ended(command.spawn().expect("sleep starts"))
}

fn watch(token: &str, leader: &Ended) -> Ended {
    let child = Command::new(env!("CARGO_BIN_EXE_yukioshi-agentd"))
        .args([WATCH_ARG, token, &leader.0.id().to_string()])
        .env_clear()
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("the watcher starts");
    Ended(child)
}

fn ends(process: &mut Ended) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if process.0.try_wait().expect("can be waited for").is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn runs(process: &mut Ended) -> bool {
    process.0.try_wait().expect("can be waited for").is_none()
}

#[test]
fn a_dead_backend_ends_the_group_and_the_marked_processes_and_nothing_else() {
    let token = "a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4";
    let mut leader = sleep(0, Some(token));
    // In the group, with no mark to see, as a system program on macOS looks.
    let mut unmarked = sleep(leader.0.id() as i32, None);
    // Left the group, and still marked.
    let mut escaped = sleep(0, Some(token));
    let mut other = sleep(0, Some("ffffffffffffffffffffffffffffffff"));
    let mut watcher = watch(token, &leader);
    // The pipe closes, as it does when the backend dies.
    drop(watcher.0.stdin.take());
    assert!(ends(&mut leader), "the job's leader runs on");
    assert!(ends(&mut unmarked), "a process of the job's group runs on");
    assert!(ends(&mut escaped), "a marked process runs on");
    assert!(ends(&mut watcher), "the watcher stays");
    assert!(runs(&mut other), "another job's process was ended");
}

#[test]
fn a_child_that_ended_normally_ends_the_watcher_and_no_process() {
    use std::io::Write;
    let token = "b1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4";
    let mut leader = sleep(0, Some(token));
    let mut watcher = watch(token, &leader);
    watcher.0.stdin.take().expect("piped").write_all(b"\n").expect("the watcher reads");
    assert!(ends(&mut watcher), "the watcher stays");
    assert!(runs(&mut leader), "a process was ended without a dead backend");
}
