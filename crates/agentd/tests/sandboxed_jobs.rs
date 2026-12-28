//! A restricted job of an agent that cannot ask (Antigravity, OpenCode) starts only when the
//! sandbox really holds it. The real backend program decides; the agents are fake programs that
//! exit at once, so a job that is accepted stays a plain start.
#![cfg(unix)]

#[allow(dead_code)]
#[path = "support/backend.rs"]
mod backend;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    time::{Duration, Instant},
};

use backend::{Backend, Client, PATIENCE};
use serde_json::{Value, json};

/// The refusal that says the sandbox is off (acp adapter, SANDBOX_OFF).
const SANDBOX_OFF: &str = "while the agent sandbox is off";

struct World {
    _root: tempfile::TempDir,
    data: PathBuf,
    work: PathBuf,
    programs: PathBuf,
}

fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let work = root.path().join("work");
    let programs = root.path().join("programs");
    for folder in [&data, &work, &programs] {
        fs::create_dir_all(folder).unwrap();
    }
    for name in ["antigravity", "opencode"] {
        let fake = programs.join(name);
        fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }
    World { _root: root, data, work, programs }
}

/// Starts the backend with the fake agents as their programs and the given sandbox setting.
fn backend(world: &World, sandbox: &str) -> Backend {
    let antigravity = format!("antigravity={}", world.programs.join("antigravity").display());
    let opencode = format!("opencode={}", world.programs.join("opencode").display());
    let extra = [
        "--agent-sandbox".to_owned(),
        sandbox.to_owned(),
        "--program".to_owned(),
        antigravity,
        "--program".to_owned(),
        opencode,
    ];
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    Backend::start_with(&world.data, &extra)
}

/// Starts a read-only job of `agent` and waits until the backend has decided about it. Gives the
/// state and the error the job ended with (or the start reply, when the start itself failed).
fn start_read_only(client: &mut Client, world: &World, agent: &str) -> (String, String) {
    let spec = json!({
        "agent": agent,
        "prompt": "list the files",
        "cwd": world.work,
        "policy": {"access": "read_only", "network": false, "rules": []},
    });
    let reply: Value = client.call("job.start", spec);
    let Some(id) = reply["result"]["id"].as_str() else {
        return (String::new(), reply.to_string());
    };
    let deadline = Instant::now() + PATIENCE;
    loop {
        let info = client.call("job.get", json!({"job": id}))["result"].clone();
        let state = info["state"].as_str().unwrap_or_default().to_owned();
        let error = info["error"].as_str().map(str::to_owned);
        let settled = !matches!(state.as_str(), "queued" | "starting" | "working");
        if (settled || error.is_some()) || Instant::now() > deadline {
            return (state, error.unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the backend refused the job at admission, with the sandbox switched off.
fn refused_for_the_sandbox(state: &str, error: &str) -> bool {
    state == "failed" && error.contains(SANDBOX_OFF)
}

fn refused_with_the_sandbox_off(agent: &str) {
    let world = world();
    let _backend = backend(&world, "off");
    let mut client = Client::connect(&world.data);
    let (state, error) = start_read_only(&mut client, &world, agent);
    assert!(refused_for_the_sandbox(&state, &error), "{agent}: {state} {error}");
}

fn accepted_with_the_sandbox_on(agent: &str) {
    let world = world();
    let _backend = backend(&world, "on");
    let mut client = Client::connect(&world.data);
    let (state, error) = start_read_only(&mut client, &world, agent);
    assert!(!state.is_empty(), "{agent} was not started: {error}");
    // Whatever the fake agent does later, the job passed admission: no refusal of the adapter.
    assert!(
        !error.contains(SANDBOX_OFF) && !error.contains("does not support"),
        "{agent}: {state} {error}"
    );
}

#[test]
fn a_restricted_antigravity_job_is_refused_with_the_sandbox_off() {
    refused_with_the_sandbox_off("antigravity");
}

#[test]
fn a_restricted_opencode_job_is_refused_with_the_sandbox_off() {
    refused_with_the_sandbox_off("opencode");
}

#[test]
fn a_restricted_antigravity_job_is_accepted_with_the_sandbox_on() {
    accepted_with_the_sandbox_on("antigravity");
}

#[test]
fn a_restricted_opencode_job_is_accepted_with_the_sandbox_on() {
    accepted_with_the_sandbox_on("opencode");
}
