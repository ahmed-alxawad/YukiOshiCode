//! Faults with a fake agent: the backend is killed while jobs run, an agent is killed in the middle
//! of a turn, a terminal holder is killed, and many clients connect at once. Each test checks what
//! the backend keeps and what it leaves behind. Linux only, because it reads /proc.
#![cfg(target_os = "linux")]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};

use serde_json::json;

#[allow(dead_code)]
#[path = "support/backend.rs"]
mod backend;

use backend::{Backend, Client, NO_SANDBOX, PATIENCE};

const WAIT: Duration = Duration::from_secs(10);

/// An agent in shell builtins only. It answers "done" to a turn, and never answers "hang".
const FAKE_AGENT: &str = r##"#!/bin/sh
init() { echo '{"type":"system","subtype":"init","session_id":"s-'$$'","model":"fake"}'; }
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=${line#*'"request_id":"'}; id=${id%%'"'*}
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"'"$id"'","response":{}}}' ;;
    *'"content":"hang"'*) init ;;
    *'"type":"user"'*)
      init
      echo '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-'$$'"}' ;;
  esac
done
"##;

/// A data folder with the fake agent as `claude` in its PATH, so that no real agent is found.
struct Data {
    _root: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Data {
    fn new() -> Data {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        fs::create_dir(&path).unwrap();
        let fake = path.join("claude");
        fs::write(&fake, FAKE_AGENT).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        Data { _root: root, path }
    }
}

/// The (pid, parent pid, command line) of every process in /proc.
fn processes() -> Vec<(u32, u32, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        // The command name is in brackets and may hold spaces: the fields come after the last one.
        let Some(rest) = stat.rfind(')').map(|end| &stat[end + 2..]) else { continue };
        let parent = rest.split(' ').nth(1).and_then(|field| field.parse().ok()).unwrap_or(0);
        let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let command = String::from_utf8_lossy(&command).replace('\0', " ");
        found.push((pid, parent, command));
    }
    found
}

/// The processes whose parent is `parent` and whose command line holds `needle`.
fn children_with(parent: u32, needle: &str) -> Vec<u32> {
    processes()
        .into_iter()
        .filter(|(_, up, command)| *up == parent && command.contains(needle))
        .map(|(pid, ..)| pid)
        .collect()
}

fn alive(pid: u32) -> bool {
    processes().iter().any(|(found, ..)| *found == pid)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn start_job(client: &mut Client, data: &Path, prompt: &str) -> String {
    let spec =
        json!({"agent": "claude", "prompt": prompt, "cwd": data, "policy": {"network": "off"}});
    let reply = client.call("job.start", spec);
    reply["result"]["id"].as_str().unwrap_or_else(|| panic!("{reply}")).to_owned()
}

fn state_of(client: &mut Client, job: &str) -> String {
    let reply = client.call("job.get", json!({"job": job}));
    reply["result"]["state"].as_str().unwrap_or("no state").to_owned()
}

fn kill(pid: u32) {
    let status = Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
    assert!(status.success(), "kill {pid}");
}

/// (a) The backend is killed by its own pid with a running job and an idle job; the restart keeps
/// both, marks the running one as not working, and leaves no agent of the old backend behind.
#[test]
fn a_killed_backend_keeps_its_jobs_and_leaves_no_agent_behind() {
    let data = Data::new();
    let mut backend = Backend::start_with(&data.path, NO_SANDBOX);
    let backend_pid = backend.0.id();
    let mut client = Client::connect(&data.path);
    let running = start_job(&mut client, &data.path, "hang");
    let idle = start_job(&mut client, &data.path, "hi");
    wait_until("the idle job", || state_of(&mut client, &idle) == "idle");
    wait_until("the running job", || state_of(&mut client, &running) == "working");
    let agents = children_with(backend_pid, "claude");
    assert!(!agents.is_empty(), "the fake agent of the running job is a child of the backend");

    backend.0.kill().unwrap();
    backend.0.wait().unwrap();
    wait_until("the agents to end with their backend", || agents.iter().all(|pid| !alive(*pid)));

    let _next = Backend::start_with(&data.path, NO_SANDBOX);
    let mut client = Client::connect(&data.path);
    let listed = client.call("job.list", json!({"all": true}))["result"].clone();
    let ids: Vec<&str> =
        listed.as_array().unwrap().iter().filter_map(|job| job["id"].as_str()).collect();
    assert!(ids.contains(&running.as_str()) && ids.contains(&idle.as_str()), "{listed}");
    assert_ne!(
        state_of(&mut client, &running),
        "working",
        "a job of the dead backend is still marked working"
    );
}

/// (b) An agent is killed in the middle of its turn: the job stops waiting for it, and the backend
/// keeps answering its clients.
#[test]
fn a_killed_agent_ends_its_turn_and_the_backend_keeps_serving() {
    let data = Data::new();
    let backend = Backend::start_with(&data.path, NO_SANDBOX);
    let mut client = Client::connect(&data.path);
    let job = start_job(&mut client, &data.path, "hang");
    wait_until("the running job", || state_of(&mut client, &job) == "working");
    let agents = children_with(backend.0.id(), "claude");
    // Two processes of the same command: the job's agent and a quota check that also starts it.
    // Both are killed, so the turn of the job is cut whichever one is its agent.
    assert!(!agents.is_empty(), "the fake agent of the job is a child of the backend");
    for pid in &agents {
        kill(*pid);
    }
    wait_until("the turn to end", || state_of(&mut client, &job) != "working");
    let listed = client.call("job.list", json!({}));
    assert!(listed["error"].is_null(), "{listed}");
}

/// (c) A terminal holder started by the test is killed by its pid: the backend stays up and keeps
/// answering, and the holder is gone.
#[test]
fn a_killed_terminal_holder_leaves_the_backend_up() {
    let data = Data::new();
    let backend = Backend::start_with(&data.path, NO_SANDBOX);
    let mut client = Client::connect(&data.path);
    let job = start_job(&mut client, &data.path, "hi");
    wait_until("the finished job", || state_of(&mut client, &job) == "idle");
    let opened = client.call("terminal.open", json!({"job": job, "cols": 80, "rows": 24}));
    let terminal = opened["result"]["id"].as_str().unwrap_or_else(|| panic!("{opened}")).to_owned();
    let holders = children_with(backend.0.id(), "terminal-holder");
    assert_eq!(holders.len(), 1, "one holder per terminal: {holders:?}");

    kill(holders[0]);
    wait_until("the holder to end", || !alive(holders[0]));
    let listed = client.call("job.list", json!({}));
    assert!(listed["error"].is_null(), "{listed}");
    client.call("terminal.close", json!({"terminal": terminal}));
}

/// (d) Fifty clients connect at once and each makes one call: none hangs or is refused, and the
/// open files of the backend return to where they were before.
#[test]
fn fifty_clients_at_once_are_all_answered_and_release_their_files() {
    let data = Data::new();
    let backend = Backend::start_with(&data.path, NO_SANDBOX);
    let pid = backend.0.id();
    drop(Client::connect(&data.path));
    let before = fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count();

    let gate = Arc::new(Barrier::new(50));
    let workers: Vec<_> = (0..50)
        .map(|_| {
            let gate = gate.clone();
            let path = data.path.clone();
            thread::spawn(move || {
                gate.wait();
                let mut client = Client::connect(&path);
                let reply = client.call("job.list", json!({}));
                assert!(reply["error"].is_null(), "{reply}");
                reply["result"].clone()
            })
        })
        .collect();
    let started = Instant::now();
    for worker in workers {
        worker.join().expect("a client did not get its answer");
    }
    assert!(started.elapsed() < PATIENCE * 3, "the clients took {:?}", started.elapsed());

    wait_until("the files to return", || {
        fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count() <= before
    });
}
