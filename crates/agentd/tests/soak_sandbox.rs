//! Thirty jobs through the finished program with the agent sandbox ON and a fake agent that the
//! sandbox can run. The fake is a shell script in a programs folder outside the job's project, so
//! the sandbox sees it as an installed program and does not need any setting weakened. Afterwards
//! no process of the run is left and no open file of the backend points into the run's folders.
//! It is ignored by default: `cargo test -p yukioshi-agentd --test soak_sandbox -- --ignored
//! --nocapture`. Linux only, because it reads /proc and needs bubblewrap.
#![cfg(target_os = "linux")]

#[allow(dead_code)]
#[path = "support/backend.rs"]
mod backend;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use backend::{Backend, Client};
use serde_json::{Value, json};

const JOBS: u64 = 30;
const JOB_PATIENCE: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(20);

/// An agent in shell builtins only: it answers a turn at once and then ends its session.
const FAKE_AGENT: &str = r##"#!/bin/sh
init() { echo '{"type":"system","subtype":"init","session_id":"s-'$$'","model":"fake"}'; }
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=${line#*'"request_id":"'}; id=${id%%'"'*}
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"'"$id"'","response":{}}}' ;;
    *'"type":"user"'*)
      init
      echo '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-'$$'"}' ;;
  esac
done
"##;

/// Processes other than the backend whose command line names the run's root folder, and open
/// files of those processes that point into it. The backend itself keeps its store files while it
/// runs, so it is left out; what the jobs leave behind is what counts.
fn holders(root: &Path, backend: u32) -> Vec<String> {
    let needle = root.to_str().unwrap().as_bytes();
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let pid = entry.file_name().to_string_lossy().into_owned();
        if pid.parse::<u32>().ok() == Some(backend) {
            continue;
        }
        let path = entry.path();
        if let Ok(cmdline) = fs::read(path.join("cmdline"))
            && cmdline.windows(needle.len()).any(|window| window == needle)
        {
            found.push(format!("pid {pid} runs under the run folder"));
        }
        if let Ok(fds) = fs::read_dir(path.join("fd")) {
            for fd in fds.flatten() {
                if let Ok(target) = fs::read_link(fd.path())
                    && target.starts_with(root)
                    && pid.parse::<u32>().ok() != Some(std::process::id())
                {
                    found.push(format!("pid {pid} holds {}", target.display()));
                }
            }
        }
    }
    found
}

/// The processes of the backend's children that are still alive or zombies.
fn children_of(backend: u32) -> usize {
    let mut count = 0;
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        let Some(end) = stat.rfind(')') else { continue };
        let mut fields = stat[end + 1..].split_whitespace();
        let _state = fields.next();
        if fields.next().and_then(|parent| parent.parse::<u32>().ok()) == Some(backend) {
            count += 1;
        }
    }
    count
}

#[test]
#[ignore = "thirty jobs under the real sandbox: see the top of this file"]
fn thirty_jobs_under_the_sandbox_all_finish_and_leave_nothing() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let programs = root.path().join("programs");
    // The job's project. It is not the home folder (the backend's HOME is the data folder), nor a
    // parent of it, which the sandbox refuses.
    let work = root.path().join("work");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&programs).unwrap();
    let fake = programs.join("claude");
    fs::write(&fake, FAKE_AGENT).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let program = format!("claude={}", fake.display());
    let server = Backend::start_with(&data, &["--agent-sandbox", "on", "--program", &program]);
    let pid = server.0.id();
    let mut client = Client::connect(&data);

    let started = Instant::now();
    let (mut done, mut failed, mut refused) = (0u64, Vec::<String>::new(), 0u64);
    for turn in 0..JOBS {
        let reply: Value = client.call(
            "job.start",
            json!({"agent": "claude", "prompt": "hi", "cwd": work, "policy": {"network": "off"}}),
        );
        let Some(id) = reply["result"]["id"].as_str().map(str::to_owned) else {
            refused += 1;
            failed.push(format!("job {turn} refused: {reply}"));
            continue;
        };
        let deadline = Instant::now() + JOB_PATIENCE;
        let state = loop {
            let info = client.call("job.get", json!({"job": id}))["result"].clone();
            let state = info["state"].as_str().unwrap_or_default().to_owned();
            let settled = !matches!(state.as_str(), "queued" | "starting" | "working");
            if settled || Instant::now() > deadline {
                break state;
            }
            thread::sleep(Duration::from_millis(50));
        };
        if matches!(state.as_str(), "done" | "idle") {
            done += 1;
        } else {
            failed.push(format!(
                "job {turn} ended as {state}: {}",
                client.call("job.get", json!({"job": id}))
            ));
        }
        client.call("job.stop", json!({"job": id}));
    }
    let elapsed = started.elapsed();

    // Give the processes a moment to be reaped, then look again.
    let settle = Instant::now() + SETTLE;
    let mut left = holders(root.path(), pid);
    while (!left.is_empty() || children_of(pid) > 0) && Instant::now() < settle {
        thread::sleep(Duration::from_millis(200));
        left = holders(root.path(), pid);
    }
    let zombies = children_of(pid);
    println!(
        "sandbox soak: jobs={JOBS} done={done} refused={refused} failed={} elapsed={:.1}s children_left={zombies}",
        failed.len() as u64 - refused,
        elapsed.as_secs_f64(),
    );
    for line in failed.iter().chain(&left) {
        println!("left: {line}");
    }
    assert!(failed.is_empty(), "jobs that did not finish: {failed:#?}");
    assert!(left.is_empty(), "holders or processes left behind: {left:#?}");
    assert_eq!(zombies, 0, "children of the backend left behind");
}
