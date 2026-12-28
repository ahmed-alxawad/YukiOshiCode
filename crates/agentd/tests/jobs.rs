//! The job tools end to end: the real backend program, the real `job-tools` subcommand that the
//! job's agent starts, and a fake `claude` that makes the tool calls its prompt names. Every test
//! has its own folder tree, including the folder of the job tools, which sits beside the data.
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

struct World {
    _root: tempfile::TempDir,
    data: PathBuf,
    work: PathBuf,
}

fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let work = root.path().join("work");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&work).unwrap();
    let fake = data.join("claude");
    fs::copy(env!("CARGO_BIN_EXE_fake-claude-jobs"), &fake).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    World { _root: root, data, work }
}

/// A prompt that makes the agent run these calls, in order.
fn calls(list: Value) -> String {
    json!({"calls": list}).to_string()
}

/// A prompt that the fake agent never answers, so the job stays working.
fn hang() -> String {
    json!({"hang": true}).to_string()
}

fn start(client: &mut Client, world: &World, prompt: &str, job_tools: bool) -> String {
    let spec =
        json!({"agent": "claude", "prompt": prompt, "cwd": world.work, "job_tools": job_tools});
    let started = client.call("job.start", spec);
    started["result"]["id"].as_str().unwrap_or_else(|| panic!("{started}")).to_owned()
}

/// Every answer that the fake agents of this test gave, in the order they were given.
fn answers(world: &World) -> Vec<String> {
    let text = fs::read_to_string(world.work.join("answers.log")).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str::<String>(line).ok()).collect()
}

/// Waits until some answer holds `needle`, and gives all the answers so far.
fn answer_with(world: &World, needle: &str) -> Vec<String> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let given = answers(world);
        if given.iter().any(|answer| answer.contains(needle)) || Instant::now() > deadline {
            return given;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn state_of(client: &mut Client, job: &str) -> String {
    let info = client.call("job.get", json!({"job": job}));
    info["result"]["state"].as_str().unwrap_or_default().to_owned()
}

/// The ids of all jobs except `job`.
fn others(client: &mut Client, job: &str) -> Vec<String> {
    let listed = client.call("job.list", json!({}));
    let jobs = listed["result"].as_array().cloned().unwrap_or_default();
    jobs.iter()
        .filter_map(|info| info["id"].as_str())
        .filter(|id| *id != job)
        .map(str::to_owned)
        .collect()
}

fn count_jobs(client: &mut Client) -> usize {
    client.call("job.list", json!({}))["result"].as_array().map_or(0, Vec::len)
}

/// The one job that has no parent: the job the user started.
fn parent_of_user_job(client: &mut Client) -> String {
    let listed = client.call("job.list", json!({}));
    let jobs = listed["result"].as_array().cloned().unwrap_or_default();
    jobs.iter()
        .find(|info| info["parent"].is_null())
        .and_then(|info| info["id"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// Polls until `check` holds, for at most the patience of the tests.
fn within_patience(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "{what} did not happen in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_user_job_starts_a_child_waits_reads_and_stops_it() {
    let world = world();
    let _backend = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    let prompt = calls(json!([
        {"tool": "job_start", "args": {"agent": "claude", "task": hang()}},
        {"tool": "job_wait", "args": {"ids": ["$LAST"], "timeout_s": 1}},
        {"tool": "job_read", "args": {"id": "$LAST"}},
        {"tool": "job_stop", "args": {"id": "$LAST"}},
    ]));
    start(&mut client, &world, &prompt, true);
    let given = answer_with(&world, "job_stop: ");
    let text = given.join("\n");
    assert!(text.contains("job_start: {\"id\""), "{text}");
    assert!(text.contains("job_wait: ") && text.contains("running"), "{text}");
    assert!(!text.contains("error"), "{text}");
    // The child is stopped by now, so it may no longer be listed: its own record says whose it is.
    let child = client.call("job.get", json!({"job": "j1"}));
    assert_eq!(child["result"]["parent"], json!(parent_of_user_job(&mut client)), "{child}");
}

#[test]
fn a_child_of_a_child_is_allowed_and_a_third_level_is_refused() {
    let world = world();
    let _backend = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    let third = calls(json!([]));
    let second = calls(json!([{"tool": "job_start", "args": {"agent": "claude", "task": third}}]));
    let first = calls(json!([
        {"tool": "job_start", "args": {"agent": "claude", "task": second}},
        {"tool": "job_wait", "args": {"ids": ["$LAST"], "timeout_s": 10}},
        {"tool": "job_read", "args": {"id": "$LAST"}},
    ]));
    let prompt = calls(json!([
        {"tool": "job_start", "args": {"agent": "claude", "task": first}},
    ]));
    start(&mut client, &world, &prompt, true);
    let given = answer_with(&world, "job_start error");
    let text = given.join("\n");
    assert!(
        text.contains("job_start error: jobs may nest only two levels deep"),
        "the third level must be refused for its depth: {text}"
    );
    assert_eq!(count_jobs(&mut client), 3, "the user job, its child and its grandchild only");
}

#[test]
fn the_end_of_a_parent_ends_its_children() {
    let world = world();
    let _backend = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    let prompt = calls(json!([{"tool": "job_start", "args": {"agent": "claude", "task": hang()}}]));
    let parent = start(&mut client, &world, &prompt, true);
    answer_with(&world, "job_start: ");
    let child = others(&mut client, &parent).pop().expect("the child");
    within_patience("the child to work", || state_of(&mut client, &child) == "working");
    client.call("job.stop", json!({"job": parent}));
    within_patience("the child to end with its parent", || {
        state_of(&mut client, &child) != "working"
    });
}

#[test]
fn a_backend_restart_fails_the_child_that_was_running() {
    let world = world();
    let mut backend = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    let prompt = calls(json!([{"tool": "job_start", "args": {"agent": "claude", "task": hang()}}]));
    let parent = start(&mut client, &world, &prompt, true);
    answer_with(&world, "job_start: ");
    let child = others(&mut client, &parent).pop().expect("the child");
    within_patience("the child to work", || state_of(&mut client, &child) == "working");
    assert!(world.work.join(".claude").is_dir(), "the job's placeholders are there while it runs");
    backend.0.kill().unwrap();
    backend.0.wait().unwrap();
    let _next = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    within_patience("the child to fail after the restart", || {
        state_of(&mut client, &child) == "failed"
    });
    // The killed backend left its placeholders behind; the restart removes the empty ones.
    for name in PLACEHOLDERS {
        assert!(!world.work.join(name).exists(), "{name} is left behind after a crash");
    }
}

/// The protected names that the sandbox makes placeholders for in a project.
const PLACEHOLDERS: [&str; 7] =
    [".claude", ".codex", ".gemini", ".opencode", ".yukioshi", ".vscode", ".envrc"];

#[test]
fn without_the_flag_an_agent_gets_no_job_tools() {
    // A project that is not trusted, or a user who switched the job tools off, sends no flag.
    let world = world();
    let _backend = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    let prompt = calls(json!([{"tool": "job_list", "args": {}}]));
    start(&mut client, &world, &prompt, false);
    let given = answer_with(&world, "job_list: ");
    assert!(given.iter().any(|a| a == "job_list: no job tools here"), "{given:?}");
    assert_eq!(count_jobs(&mut client), 1, "no child may be started");
}

#[test]
fn a_call_with_a_wrong_secret_is_refused() {
    let world = world();
    let _backend = Backend::start(&world.data);
    let mut client = Client::connect(&world.data);
    let prompt = calls(json!([{"tool": "job_list", "args": {}, "wrong_secret": true}]));
    start(&mut client, &world, &prompt, true);
    let given = answer_with(&world, "job_list ");
    assert!(given.iter().any(|a| a.starts_with("job_list error")), "{given:?}");
}
