//! The whole path of a job in the Docker VM, through the real backend program: a job with
//! `isolation: "docker"` starts a container from an image that is already on this computer, the
//! fake `claude` asks a permission question that the client answers, the job finishes with a
//! result; a second job is stopped in the middle of its run. Afterwards nothing of ours is left:
//! no container, no network, no relay folder, no placeholder in the project, no process of ours.
//!
//! The fake agent is a shell script outside the project folder, named `claude`. The image's PATH
//! finds it because a test-only `docker` wrapper, in the backend's PATH, adds a read-only mount of
//! the fake at `/usr/local/bin/claude` on every `create` and `run`. The wrapper changes nothing
//! else: the real safety flags are checked on the create line. It runs only when
//! YUKIOSHI_VM_REAL_TEST=1 is set, and only with the image `redis:7`, which it never pulls. The
//! tests touch only the containers and networks of their own backend (names carry its process id).
#![cfg(unix)]

#[allow(dead_code)]
#[path = "support/backend.rs"]
mod backend;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use backend::{Backend, Client, NO_SANDBOX, PATIENCE};
use serde_json::{Value, json};
use yukioshi_agent_vm::NAME_PREFIX;

/// The one image these tests use. It is on this computer; the backend never pulls it.
const IMAGE: &str = "redis:7";
/// An image that is not on this computer: the job must be refused, not downloaded.
const MISSING: &str = "yukioshi-test-missing-image:none";
/// Longest wait for a container to be stopped and removed (the grace is 10 s).
const GONE: Duration = Duration::from_secs(60);
/// The safety flags of every container, as the create line must carry them.
const SAFETY_FLAGS: &[&str] = &[
    "--read-only",
    "--cap-drop=ALL",
    "--security-opt=no-new-privileges",
    "--network=none",
    "--entrypoint=claude",
];

/// Whether the real test is switched on; prints why it is not.
fn enabled() -> bool {
    if std::env::var_os("YUKIOSHI_VM_REAL_TEST").is_none() {
        eprintln!("skipped: set YUKIOSHI_VM_REAL_TEST=1 to run the real Docker VM test");
        return false;
    }
    true
}

/// The fake `claude`, in the same shell style as the program tests. The prompt decides:
/// "ask me" raises a permission request and finishes when it is allowed; "hang" never answers.
/// It writes nothing: the container's home is read-only.
const FAKE_CLAUDE: &str = r##"#!/bin/sh
say() { echo "$1"; }
finish() {
  say '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"all done"}]}}'
  say '{"type":"result","subtype":"success","is_error":false,"result":"all done","session_id":"s-1"}'
}
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=${line#*'"request_id":"'}; id=${id%%'"'*}
      say '{"type":"control_response","response":{"subtype":"success","request_id":"'"$id"'","response":{}}}' ;;
    *'"behavior":"allow"'*) finish ;;
    *'ask me'*)
      say '{"type":"system","subtype":"init","session_id":"s-1","model":"fake"}'
      say '{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"make"},"tool_use_id":"t-1"}}' ;;
    *'"content":"hang"'*) say '{"type":"system","subtype":"init","session_id":"s-1","model":"fake"}' ;;
    *'"type":"user"'*) say '{"type":"system","subtype":"init","session_id":"s-1","model":"fake"}'; finish ;;
  esac
done
"##;

struct World {
    _root: tempfile::TempDir,
    data: PathBuf,
    work: PathBuf,
    /// Where the wrapper writes each `create` and `run` line, one argument per line.
    calls: PathBuf,
}

/// A data folder, an empty project folder, and in the data folder (the backend's PATH is its data
/// folder): the fake `claude`, which the host finds as an installed agent, and the `docker`
/// wrapper. The fake is never run on the host: every job here runs in the VM.
fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let work = root.path().join("work");
    for folder in [&data, &work] {
        fs::create_dir_all(folder).unwrap();
    }
    let program = data.join("claude");
    fs::write(&program, FAKE_CLAUDE).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let calls = root.path().join("docker-calls.txt");
    write_docker_wrapper(&data, &program, &calls);
    World { _root: root, data, work, calls }
}

/// The test-only `docker`: the backend finds it first in its PATH, before `/usr/bin`. It is the
/// real `/usr/bin/docker` with one addition: `create` and `run` get a read-only mount of the fake
/// at `/usr/local/bin/claude`, so the bare name `claude` is on the image's PATH. Every other
/// argument is passed on unchanged.
fn write_docker_wrapper(data: &Path, program: &Path, calls: &Path) {
    let script = format!(
        "#!/bin/sh\n\
         case \"$1\" in\n\
         create|run)\n\
         cmd=$1; shift\n\
         {{ printf '%s\\n' \"$cmd\" \"$@\"; echo ---; }} >> '{calls}'\n\
         exec /usr/bin/docker \"$cmd\" '--mount=type=bind,source={program},target=/usr/local/bin/claude,readonly' \"$@\" ;;\n\
         esac\n\
         exec /usr/bin/docker \"$@\"\n",
        calls = calls.display(),
        program = program.display(),
    );
    let wrapper = data.join("docker");
    fs::write(&wrapper, script).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The backend with the VM on for every job and the given image. The agent is `claude`, the
/// default program name, so the VM looks it up in the image's PATH.
fn backend(world: &World, image: &str) -> Backend {
    let extra = [NO_SANDBOX[0], NO_SANDBOX[1], "--agent-vm", "docker", "--vm-image", image];
    Backend::start_with(&world.data, &extra)
}

/// The names of the entries of a folder, sorted.
fn entries(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn engine(args: &[&str]) -> String {
    let output = Command::new("docker").args(args).output().expect("docker runs");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The containers that this backend made and that still exist.
fn containers_of(backend: &Backend) -> Vec<String> {
    let prefix = format!("{NAME_PREFIX}{}-", backend.0.id());
    engine(&["ps", "--all", "--format", "{{.Names}}"])
        .lines()
        .filter(|name| name.starts_with(&prefix))
        .map(str::to_owned)
        .collect()
}

/// The networks of this backend's jobs that still exist (named with its process id).
fn networks_of(backend: &Backend) -> Vec<String> {
    let id = backend.0.id().to_string();
    engine(&["network", "ls", "--format", "{{.Name}}"])
        .lines()
        .filter(|name| name.starts_with("yukioshi-") && name.contains(&id))
        .map(str::to_owned)
        .collect()
}

/// The command lines of processes that name this backend's containers (the engine client).
fn processes_of(backend: &Backend) -> Vec<String> {
    let prefix = format!("{NAME_PREFIX}{}-", backend.0.id());
    let listed = Command::new("ps").args(["-eo", "args="]).output().expect("ps runs");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|line| line.contains(&prefix))
        .map(str::to_owned)
        .collect()
}

/// The relay folders of the jobs. Only the `service` level makes them; none may be left.
fn relay_folders(world: &World) -> Vec<String> {
    let relays = world.data.join("jobs").join("vm-relays");
    if relays.exists() { entries(&relays) } else { Vec::new() }
}

/// The arguments of the first `create` call, as the wrapper saw them.
fn create_line(world: &World) -> Vec<String> {
    let log = fs::read_to_string(&world.calls).expect("the wrapper logged the calls");
    log.split("---\n")
        .map(|call| call.lines().map(str::to_owned).collect::<Vec<_>>())
        .find(|call| call.first().is_some_and(|word| word == "create"))
        .expect("the backend made a container")
}

/// Polls until `done` holds, or the time is up. Returns whether it held.
fn wait_for(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    done()
}

/// The job id of a start reply, or the whole reply when the start was refused.
fn job_id(reply: &Value) -> Result<String, String> {
    reply["result"]["id"].as_str().map(str::to_owned).ok_or_else(|| reply.to_string())
}

fn job_spec(world: &World, prompt: &str) -> Value {
    json!({
        "agent": "claude",
        "prompt": prompt,
        "cwd": world.work,
        "isolation": "docker",
        "policy": {"network": "off"},
    })
}

/// Waits until the job is in `state` (or the patience ends); returns the last job record.
fn job_in_state(client: &mut Client, job: &str, state: &str) -> Value {
    let deadline = Instant::now() + PATIENCE * 6;
    loop {
        let info = client.call("job.get", json!({"job": job}))["result"].clone();
        if info["state"] == state || Instant::now() > deadline {
            return info;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// After a job ends: no container, network, process or relay folder of the backend, and the
/// project holds exactly what it held before.
fn assert_nothing_left(world: &World, backend: &Backend, before: &[String]) {
    assert!(wait_for(GONE, || containers_of(backend).is_empty()), "a container is left");
    assert!(networks_of(backend).is_empty(), "a network is left");
    assert!(wait_for(GONE, || processes_of(backend).is_empty()), "a process is left");
    assert!(relay_folders(world).is_empty(), "a relay folder is left");
    assert_eq!(entries(&world.work), before, "the project holds something of the job");
}

#[test]
fn a_docker_job_asks_a_question_gets_the_answer_and_finishes() {
    if !enabled() {
        return;
    }
    let world = world();
    let before = entries(&world.work);
    let mut backend = backend(&world, IMAGE);
    let mut client = Client::connect(&world.data);

    let reply = client.call("job.start", job_spec(&world, "ask me"));
    let job = job_id(&reply).unwrap_or_else(|reply| panic!("not started: {reply}"));
    let waited = client.call("job.wait", json!({"jobs": [job], "seconds": 60}));
    assert_eq!(
        waited["result"][0]["state"], "waiting",
        "the question did not reach the client: {waited}"
    );
    let request = waited["result"][0]["requests"][0]["id"].clone();
    assert!(!containers_of(&backend).is_empty(), "the job runs in no container");
    let create = create_line(&world);
    for flag in SAFETY_FLAGS {
        assert!(create.iter().any(|arg| arg == flag), "{flag} is not on the create line");
    }

    client.call(
        "job.answer",
        json!({"job": job, "request": request, "answer": {"decision": "allow"}}),
    );
    let waited = client.call("job.wait", json!({"jobs": [job], "seconds": 60}));
    assert_eq!(waited["result"][0]["state"], "idle", "{waited}");
    let result = client.call("job.result", json!({"job": job}));
    assert_eq!(result["result"]["text"], "all done", "{result}");

    // The session ends with the job: its container and its folders are gone.
    client.call("job.stop", json!({"job": job}));
    assert_nothing_left(&world, &backend, &before);
    assert!(backend.0.try_wait().unwrap().is_none(), "the backend ended");
}

#[test]
fn a_docker_job_stopped_in_the_middle_leaves_nothing_behind() {
    if !enabled() {
        return;
    }
    let world = world();
    let before = entries(&world.work);
    let mut backend = backend(&world, IMAGE);
    let mut client = Client::connect(&world.data);

    let reply = client.call("job.start", job_spec(&world, "hang"));
    let job = job_id(&reply).unwrap_or_else(|reply| panic!("not started: {reply}"));
    let info = job_in_state(&mut client, &job, "working");
    assert_eq!(info["state"], "working", "{info}");
    assert!(wait_for(PATIENCE, || containers_of(&backend).len() == 1), "no container runs");

    let stopped = client.call("job.stop", json!({"job": job}));
    assert!(stopped["error"].is_null(), "{stopped}");
    assert_nothing_left(&world, &backend, &before);
    assert!(backend.0.try_wait().unwrap().is_none(), "the backend ended");
}

#[test]
fn a_docker_job_with_a_missing_image_is_refused_and_nothing_is_pulled() {
    if !enabled() {
        return;
    }
    let world = world();
    let before = entries(&world.work);
    let mut backend = backend(&world, MISSING);
    let mut client = Client::connect(&world.data);

    let reply = client.call("job.start", job_spec(&world, "ask me"));
    let job = job_id(&reply).unwrap_or_else(|reply| panic!("not started: {reply}"));
    let info = job_in_state(&mut client, &job, "failed");
    let error = info["error"].as_str().unwrap_or_default();
    assert_eq!(info["state"], "failed", "{info}");
    assert!(error.contains(MISSING) && error.contains("not on this computer"), "{error}");
    assert!(containers_of(&backend).is_empty(), "a container was made");
    assert!(
        engine(&["image", "ls", "--format", "{{.Repository}}:{{.Tag}}"])
            .lines()
            .all(|line| line != MISSING)
    );
    assert_eq!(entries(&world.work), before);
    assert!(backend.0.try_wait().unwrap().is_none(), "the backend ended");
}
