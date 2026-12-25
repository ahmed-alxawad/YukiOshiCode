//! Real processes, started through the supervisor and through plain `std` where
//! the test needs a process the supervisor did not start.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use yukioshi_agent_protocol::{ChildIo, ProcessSpec, Spawner};
use yukioshi_agent_supervisor::Supervisor;

fn sh(script: &str, cwd: &Path) -> ProcessSpec {
    ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: cwd.to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
    }
}

/// Whether a process still runs: a zombie has ended, so it does not count.
fn is_running(pid: u32) -> bool {
    let out = StdCommand::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Waits for the processes to end, polling briefly; returns the ones still running at the deadline.
async fn still_running(pids: &[u32]) -> Vec<u32> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let running: Vec<u32> = pids.iter().copied().filter(|&pid| is_running(pid)).collect();
        if running.is_empty() || Instant::now() > deadline {
            return running;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn state_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

async fn next_line(
    lines: &mut tokio::io::Lines<BufReader<Box<dyn tokio::io::AsyncRead + Send + Unpin>>>,
) -> String {
    lines.next_line().await.unwrap().unwrap()
}

#[tokio::test]
async fn stop_ends_grandchildren_including_one_that_moved_to_another_group() {
    let state = state_dir();
    let work = state_dir();
    let supervisor = Supervisor::start(state.path().to_path_buf()).unwrap();
    // With job control, each background job gets a group of its own.
    let script = "set -m; sleep 600 & echo $!; sleep 601 & echo $!; wait";
    let ChildIo { stdout, control, .. } = supervisor.spawn(sh(script, work.path())).await.unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let grandchildren: Vec<u32> = vec![
        next_line(&mut lines).await.trim().parse().unwrap(),
        next_line(&mut lines).await.trim().parse().unwrap(),
    ];
    assert!(grandchildren.iter().all(|&pid| is_running(pid)));

    control.stop(Duration::from_secs(1)).await;

    assert_eq!(still_running(&grandchildren).await, Vec::<u32>::new());
}

#[tokio::test]
async fn stop_ends_a_child_that_ignores_the_first_signal() {
    let state = state_dir();
    let work = state_dir();
    let supervisor = Supervisor::start(state.path().to_path_buf()).unwrap();
    let script = "trap '' TERM; echo ready; while :; do sleep 1; done";
    let ChildIo { stdout, control, .. } = supervisor.spawn(sh(script, work.path())).await.unwrap();
    let mut lines = BufReader::new(stdout).lines();
    assert_eq!(next_line(&mut lines).await, "ready");

    let started = Instant::now();
    let info = control.stop(Duration::from_millis(300)).await;

    assert_eq!(info.signal, Some(libc::SIGKILL));
    assert!(started.elapsed() < Duration::from_secs(5), "the force came after the grace period");
}

#[tokio::test]
async fn stop_closes_the_input_so_a_child_that_reads_to_the_end_ends_without_a_signal() {
    let state = state_dir();
    let work = state_dir();
    let supervisor = Supervisor::start(state.path().to_path_buf()).unwrap();
    let ChildIo { control, .. } =
        supervisor.spawn(sh("cat > /dev/null", work.path())).await.unwrap();

    let started = Instant::now();
    let info = control.stop(Duration::from_secs(5)).await;

    assert_eq!(info.code, Some(0), "the child ends by itself when its input closes");
    assert!(started.elapsed() < Duration::from_secs(4), "the grace period was waited out");
}

#[tokio::test]
async fn stderr_is_read_to_the_end_and_only_its_last_part_is_kept() {
    let state = state_dir();
    let work = state_dir();
    let supervisor = Supervisor::start(state.path().to_path_buf()).unwrap();
    let script = "head -c 1000000 /dev/zero >&2; echo the-end >&2";
    let ChildIo { control, .. } = supervisor.spawn(sh(script, work.path())).await.unwrap();

    let info = control.wait().await;

    assert_eq!(info.code, Some(0));
    let tail = control.stderr_tail();
    assert!(tail.ends_with("the-end\n"), "the last line is kept");
    assert!(tail.len() <= 64 << 10, "at most 64 KB is kept, got {}", tail.len());
}

#[tokio::test]
async fn a_child_that_ends_at_once_reports_its_exit_and_stop_returns_it_again() {
    let state = state_dir();
    let work = state_dir();
    let supervisor = Supervisor::start(state.path().to_path_buf()).unwrap();
    let ChildIo { control, .. } = supervisor.spawn(sh("exit 3", work.path())).await.unwrap();

    assert_eq!(control.wait().await.code, Some(3));
    assert_eq!(control.stop(Duration::from_secs(5)).await.code, Some(3));
}

#[tokio::test]
async fn a_restart_ends_the_marked_leftovers_and_leaves_other_processes_alone() {
    let state = state_dir();
    let work = state_dir();
    let first = Supervisor::start(state.path().to_path_buf()).unwrap();
    let ChildIo { stdout, control, .. } =
        first.spawn(sh("sleep 600 & echo $!; wait", work.path())).await.unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let grandchild: u32 = next_line(&mut lines).await.trim().parse().unwrap();
    // Not started by the supervisor, so it carries no mark and must survive.
    let mut bystander = StdCommand::new("sleep").arg("600").spawn().unwrap();

    // The backend "dies" here: the next start finds the record left behind.
    let _next = Supervisor::start(state.path().to_path_buf()).unwrap();

    assert_eq!(still_running(&[grandchild]).await, Vec::<u32>::new());
    let info = control.wait().await;
    assert!(info.signal.is_some() || info.code.is_some());
    assert!(bystander.try_wait().unwrap().is_none(), "a process without the mark is not ended");
    bystander.kill().unwrap();
    bystander.wait().unwrap();
}
