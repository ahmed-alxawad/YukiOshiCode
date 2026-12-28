//! Real processes, started through the supervisor and through plain `std` where
//! the test needs a process the supervisor did not start.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use yukioshi_agent_protocol::{ChildIo, ProcessSpec, Spawner};
use yukioshi_agent_sandbox::{Layout, Sandbox, Setting};
use yukioshi_agent_supervisor::Supervisor;

/// The sandbox of the tests: the state folder is YukiOshi's own and stays hidden from the children.
fn sandbox_for(state: &Path) -> Sandbox {
    let layout = Layout {
        home: state.join("no-home"),
        backend: state.to_path_buf(),
        job_tools: state.join("jobs"),
    };
    Sandbox::new(Setting::On, layout)
}

fn sh(script: &str, cwd: &Path) -> ProcessSpec {
    ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: cwd.to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

/// Whether a process still runs: a zombie has ended, so it does not count.
fn is_running(pid: u32) -> bool {
    let out = StdCommand::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Waits for the processes to end, polling briefly; returns the ones still running at the deadline.
/// A pid a child printed, mapped to the host's pid. Inside the sandbox's pid namespace a process
/// reports its namespace pid, which the host knows by another number. The host pid is the process
/// under the child's monitor that has this namespace pid.
#[cfg(target_os = "linux")]
fn host_pid(monitor: u32, reported: u32) -> u32 {
    let Ok(entries) = std::fs::read_dir("/proc") else { panic!("no /proc") };
    let found = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .find(|&pid| has_namespace_pid(pid, reported) && is_below(pid, monitor));
    found.unwrap_or_else(|| panic!("no host process for the reported pid {reported}"))
}

#[cfg(target_os = "linux")]
fn has_namespace_pid(pid: u32, reported: u32) -> bool {
    let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else { return false };
    let Some(line) = status.lines().find_map(|line| line.strip_prefix("NSpid:")) else {
        return false;
    };
    let ids: Vec<&str> = line.split_whitespace().collect();
    // Two numbers: the host's and the namespace's. Only a process in a namespace has two.
    ids.len() == 2 && ids[1].parse::<u32>() == Ok(reported)
}

/// Whether `pid` is `ancestor` or started from it, following the parent of each process.
#[cfg(target_os = "linux")]
fn is_below(mut pid: u32, ancestor: u32) -> bool {
    while pid > 1 {
        if pid == ancestor {
            return true;
        }
        let Some(parent) = parent_of(pid) else { return false };
        pid = parent;
    }
    false
}

#[cfg(target_os = "linux")]
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(not(target_os = "linux"))]
fn host_pid(_monitor: u32, reported: u32) -> u32 {
    reported
}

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
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
    // With job control, each background job gets a group of its own.
    let script = "set -m; sleep 600 & echo $!; sleep 601 & echo $!; wait";
    let ChildIo { stdout, control, .. } = supervisor.spawn(sh(script, work.path())).await.unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let monitor = control.pid().unwrap();
    let grandchildren: Vec<u32> = vec![
        host_pid(monitor, next_line(&mut lines).await.trim().parse().unwrap()),
        host_pid(monitor, next_line(&mut lines).await.trim().parse().unwrap()),
    ];
    assert!(grandchildren.iter().all(|&pid| is_running(pid)));

    control.stop(Duration::from_secs(1)).await;

    assert_eq!(still_running(&grandchildren).await, Vec::<u32>::new());
}

#[tokio::test]
async fn stop_gives_the_agent_its_polite_signal_and_its_own_exit_code() {
    let state = state_dir();
    let work = state_dir();
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
    let script = "trap 'echo bye; exit 5' TERM; echo ready; while :; do sleep 0.1; done";
    let ChildIo { stdout, control, .. } = supervisor.spawn(sh(script, work.path())).await.unwrap();
    let mut lines = BufReader::new(stdout).lines();
    assert_eq!(next_line(&mut lines).await, "ready");

    let info = control.stop(Duration::from_secs(5)).await;

    assert_eq!(info.code, Some(5), "the agent itself must take the polite signal");
    assert_eq!(info.signal, None);
}

#[tokio::test]
async fn stop_ends_a_child_that_ignores_the_first_signal() {
    let state = state_dir();
    let work = state_dir();
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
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
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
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
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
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
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
    let ChildIo { control, .. } = supervisor.spawn(sh("exit 3", work.path())).await.unwrap();

    assert_eq!(control.wait().await.code, Some(3));
    assert_eq!(control.stop(Duration::from_secs(5)).await.code, Some(3));
}

#[tokio::test]
async fn a_restart_ends_the_marked_leftovers_and_leaves_other_processes_alone() {
    let state = state_dir();
    let work = state_dir();
    let first = Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
    let ChildIo { stdout, control, .. } =
        first.spawn(sh("sleep 600 & echo $!; wait", work.path())).await.unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let monitor = control.pid().unwrap();
    let grandchild = host_pid(monitor, next_line(&mut lines).await.trim().parse().unwrap());
    // Not started by the supervisor, so it carries no mark and must survive.
    let mut bystander = StdCommand::new("sleep").arg("600").spawn().unwrap();

    // The backend "dies" here: the next start finds the record left behind.
    let _next = Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();

    assert_eq!(still_running(&[grandchild]).await, Vec::<u32>::new());
    let info = control.wait().await;
    assert!(info.signal.is_some() || info.code.is_some());
    assert!(bystander.try_wait().unwrap().is_none(), "a process without the mark is not ended");
    bystander.kill().unwrap();
    bystander.wait().unwrap();
}

/// The watcher is started with the child's mark and pid, and is told when the child has ended.
#[tokio::test]
async fn each_child_gets_a_watcher_that_is_told_of_its_end() {
    let state = tempfile::tempdir().unwrap();
    let seen = state.path().join("seen");
    let watcher = state.path().join("watcher");
    let script =
        format!("#!/bin/sh\necho \"$1 $3\" > {seen}\ncat >> {seen}\n", seen = seen.display());
    std::fs::write(&watcher, script).unwrap();
    std::fs::set_permissions(&watcher, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .unwrap();
    let supervisor = Supervisor::start(state.path().join("state"), sandbox_for(state.path()))
        .unwrap()
        .with_exit_watcher(watcher);
    let project = tempfile::tempdir().unwrap();
    let io = supervisor.spawn(sh("exit 0", project.path())).await.unwrap();
    let pid = io.control.pid().unwrap();
    io.control.wait().await;
    // The byte after the first line is what keeps the watcher from ending anything.
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), format!("--end-with-backend {pid}\n\n"));
}
