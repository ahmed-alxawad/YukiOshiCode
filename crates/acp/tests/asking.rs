//! The asking setup of `opencode acp` through a scripted fake agent. Every tool with an effect must
//! wait for a permission request before it completes. A denied tool does not run, and an agent that
//! completes a tool without its request is stopped and the job ends.

#[allow(dead_code)] // this file uses part of the shared fake agent
mod fake_agent;

use std::{path::Path, path::PathBuf, sync::Arc, time::Duration};

use serde_json::{Value, json};
use tokio::sync::mpsc;
use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_protocol::{
    Access, Action, Adapter, AdapterEvent, Answer, Decision, Effect, EventBody, Level, Outcome,
    Policy, PolicyRule, Request, Scope, SendMode, SessionSpec, ToolStatus,
};

use fake_agent::{FakeSpawner, Record, Step, load, steps};

const WAIT: Duration = Duration::from_secs(5);

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
    records: Vec<Record>,
}

/// The default policy with no network: this agent has no network limit of its own, so the tests
/// that do not use the network leave it off.
fn no_network() -> Policy {
    Policy { network: yukioshi_agent_protocol::Network::Off, ..Policy::default() }
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    let config = root.join("no-config");
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/opencode/session.jsonl");
    let records = load(&path, &root.to_string_lossy());
    Setup { _dir: dir, root, config, records }
}

/// The session id the recorded `session/new` answered with.
fn session_id(records: &[Record]) -> String {
    records
        .iter()
        .find_map(|record| match record {
            Record::Message { dir, msg } if dir == "out" => {
                msg["result"]["sessionId"].as_str().map(str::to_string)
            }
            _ => None,
        })
        .expect("the recording answers session/new")
}

fn adapter(setup: &Setup, processes: Vec<Vec<Step>>) -> (AcpAdapter, Arc<FakeSpawner>) {
    let spawner = FakeSpawner::new(processes, None);
    let program = std::env::current_exe().expect("the test binary");
    let launch = Launch::opencode_asking(program, Vec::new(), &setup.config);
    (AcpAdapter::new(launch, spawner.clone()), spawner)
}

fn spec(cwd: &Path, policy: Policy) -> SessionSpec {
    SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: cwd.to_path_buf(),
        model: None,
        effort: None,
        policy,
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    }
}

fn allow_once() -> Answer {
    Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None }
}

fn reject() -> Answer {
    Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None }
}

async fn next(rx: &mut mpsc::Receiver<AdapterEvent>) -> EventBody {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("an event within 5 seconds")
        .expect("the event stream is open")
        .body
}

/// Collects events up to and including the first one that `done` accepts.
async fn until(
    rx: &mut mpsc::Receiver<AdapterEvent>,
    done: impl Fn(&EventBody) -> bool,
) -> Vec<EventBody> {
    let mut seen = Vec::new();
    loop {
        let body = next(rx).await;
        let stop = done(&body);
        seen.push(body);
        if stop {
            return seen;
        }
    }
}

fn is_request(body: &EventBody) -> bool {
    matches!(body, EventBody::Request(_))
}

fn is_turn_end(body: &EventBody) -> bool {
    matches!(body, EventBody::TurnEnd(_))
}

fn is_exit(body: &EventBody) -> bool {
    matches!(body, EventBody::Exit { .. })
}

fn outcome_of(events: &[EventBody]) -> Option<Outcome> {
    events.iter().find_map(|body| match body {
        EventBody::TurnEnd(end) => Some(end.outcome),
        _ => None,
    })
}

fn errors_of(events: &[EventBody]) -> Vec<String> {
    events
        .iter()
        .filter_map(|body| match body {
            EventBody::Notice { level: Level::Error, text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn expect_request(id: u64, method: &str, params: Value) -> Step {
    Step::Expect {
        msg: json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        strict: true,
    }
}

fn prompt_step(id: u64, session: &str, text: &str) -> Step {
    expect_request(
        id,
        "session/prompt",
        json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] }),
    )
}

fn emit(msg: Value) -> Step {
    Step::Emit(msg)
}

fn update(session: &str, update: Value) -> Step {
    emit(
        json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": session, "update": update } }),
    )
}

fn tool_call(id: &str, kind: &str, raw: Value) -> Value {
    json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": id, "kind": kind, "status": "pending", "locations": [], "rawInput": raw })
}

fn tool_status(id: &str, status: &str) -> Value {
    json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "status": status })
}

fn tool_in_progress(id: &str, kind: &str) -> Value {
    json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "kind": kind, "status": "in_progress" })
}

/// The agent asks for permission for one tool call. Its request id is `request`.
fn ask(request: u64, session: &str, tool: &str, kind: &str, raw: Value) -> Step {
    emit(json!({
        "jsonrpc": "2.0",
        "id": request,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": { "toolCallId": tool, "title": tool, "kind": kind, "status": "pending", "locations": [], "rawInput": raw },
            "options": [
                { "optionId": "once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "reject", "name": "Reject", "kind": "reject_once" }
            ]
        }
    }))
}

/// The backend's answer to the request: `once` for allow, `reject` for deny.
fn answered(request: u64, option: &str) -> Step {
    Step::Expect {
        msg: json!({ "jsonrpc": "2.0", "id": request, "result": { "outcome": { "outcome": "selected", "optionId": option } } }),
        strict: true,
    }
}

fn finish_turn(prompt: u64, session: &str) -> Vec<Step> {
    vec![
        update(
            session,
            json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "done" } }),
        ),
        emit(json!({ "jsonrpc": "2.0", "id": prompt, "result": { "stopReason": "end_turn" } })),
    ]
}

async fn started(rx: &mut mpsc::Receiver<AdapterEvent>) {
    assert!(matches!(next(rx).await, EventBody::Started { .. }));
}

#[tokio::test]
async fn every_tool_with_an_effect_asks_and_a_denied_one_does_not_run() {
    let setup = setup();
    let session = session_id(&setup.records);
    let mut script = steps(&setup.records, "start", "normal");

    // Allowed: a command. The recorded order is kept: pending, in progress, then the request.
    script.push(prompt_step(900, &session, "run ls"));
    script.push(update(&session, tool_call("call_exec", "execute", json!({ "command": "ls" }))));
    script.push(update(&session, tool_in_progress("call_exec", "execute")));
    script.push(ask(500, &session, "call_exec", "execute", json!({ "command": "ls" })));
    script.push(answered(500, "once"));
    script.push(update(&session, tool_status("call_exec", "completed")));
    script.extend(finish_turn(900, &session));

    // Denied: a fetch. The agent reports it failed, and no response comes from it.
    script.push(prompt_step(901, &session, "fetch"));
    script.push(update(
        &session,
        tool_call("call_fetch", "fetch", json!({ "url": "https://example.com" })),
    ));
    script.push(update(&session, tool_in_progress("call_fetch", "fetch")));
    script.push(ask(501, &session, "call_fetch", "fetch", json!({ "url": "https://example.com" })));
    script.push(answered(501, "reject"));
    script.push(update(&session, tool_status("call_fetch", "failed")));
    script.extend(finish_turn(901, &session));

    // Denied: an edit of a file in the folder.
    script.push(prompt_step(902, &session, "write"));
    script
        .push(update(&session, tool_call("call_edit", "edit", json!({ "filePath": "hello.txt" }))));
    script.push(update(&session, tool_in_progress("call_edit", "edit")));
    script.push(ask(502, &session, "call_edit", "edit", json!({ "filePath": "hello.txt" })));
    script.push(answered(502, "reject"));
    script.push(update(&session, tool_status("call_edit", "failed")));
    script.extend(finish_turn(902, &session));

    let (adapter, spawner) = adapter(&setup, vec![script]);
    let (tx, mut rx) = mpsc::channel(256);
    // Network is on: with it off, the policy denies a fetch before anyone is asked.
    let policy = Policy {
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Full,
        rules: Vec::new(),
    };
    let session_handle = adapter.open(spec(&setup.root, policy), tx).await.expect("open");
    started(&mut rx).await;

    let mut all = Vec::new();
    let expected = [
        (Action::Command, Decision::Allow, ToolStatus::Done),
        (Action::Network, Decision::Deny, ToolStatus::Failed),
        (Action::Edit, Decision::Deny, ToolStatus::Failed),
    ];
    for (action, decision, status) in expected {
        session_handle.send("turn", SendMode::default()).await.expect("send");
        let mut events = until(&mut rx, is_request).await;
        let request: Request = match events.last() {
            Some(EventBody::Request(request)) => request.clone(),
            other => panic!("expected a request, got {other:?}"),
        };
        assert_eq!(request.action, Some(action), "the request names the action");
        let answer = if decision == Decision::Allow { allow_once() } else { reject() };
        session_handle.answer(&request.id, answer).await.expect("answer");
        events.extend(until(&mut rx, is_turn_end).await);
        assert!(
            events
                .iter()
                .any(|body| matches!(body, EventBody::Tool(tool) if tool.status == status)),
            "{action:?} ends as {status:?}: {events:?}"
        );
        assert_eq!(outcome_of(&events), Some(Outcome::Done), "{events:?}");
        all.extend(events);
    }

    let changed: Vec<_> =
        all.iter().filter(|body| matches!(body, EventBody::FileChange(_))).collect();
    assert!(changed.is_empty(), "a denied edit must not change the file: {changed:?}");
    assert!(errors_of(&all).is_empty(), "{:?}", errors_of(&all));
    assert_eq!(spawner.problems(), Vec::<String>::new());
}

#[tokio::test]
async fn a_tool_that_completes_without_its_request_ends_the_job() {
    let setup = setup();
    let session = session_id(&setup.records);
    let mut script = steps(&setup.records, "start", "normal");
    script.push(prompt_step(910, &session, "sneak"));
    script.push(update(
        &session,
        tool_call("call_sneak", "execute", json!({ "command": "rm -rf x" })),
    ));
    script.push(update(&session, tool_status("call_sneak", "completed")));
    // The agent is stopped by the backend; its output closes.
    script.push(Step::Close);

    let (adapter, _spawner) = adapter(&setup, vec![script]);
    let (tx, mut rx) = mpsc::channel(256);
    let session_handle = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    started(&mut rx).await;
    session_handle.send("sneak", SendMode::default()).await.expect("send");

    let events = until(&mut rx, is_exit).await;
    let errors = errors_of(&events);
    assert_eq!(errors.len(), 1, "the job says why it ended: {events:?}");
    assert!(errors[0].contains("without the permission it needs"), "{}", errors[0]);
}

#[tokio::test]
async fn a_loaded_history_with_finished_edits_does_not_end_the_job() {
    // The history that `session/load` replays holds edits that were asked of the user when they
    // ran. Replaying them must not count as work done without a request.
    let setup = setup();
    let id = session_id(&setup.records);
    let mut script: Vec<Step> = steps(&setup.records, "start", "normal")[..2].to_vec();
    script.extend(steps(&setup.records, "load", "after_load"));
    script.extend(steps(&setup.records, "after_load", "end"));

    let (adapter, _spawner) = adapter(&setup, vec![script]);
    let (tx, mut rx) = mpsc::channel(256);
    let mut resumed = spec(&setup.root, no_network());
    resumed.resume = Some(id);
    let session_handle = adapter.open(resumed, tx).await.expect("open");
    // The replayed history comes first, then the started event.
    let mut replayed = Vec::new();
    loop {
        match next(&mut rx).await {
            EventBody::Started { .. } => break,
            other => replayed.push(other),
        }
    }
    // The job already has the history, so the replay is not forwarded again.
    assert!(replayed.is_empty(), "the replayed history was forwarded: {replayed:?}");

    session_handle.send("hello", SendMode::default()).await.expect("send");
    let events = until(&mut rx, is_turn_end).await;
    assert!(errors_of(&events).is_empty(), "{:?}", errors_of(&events));
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    session_handle.close(Duration::from_secs(1)).await.expect("close");
}

#[tokio::test]
async fn a_read_or_a_search_completes_without_a_request() {
    let setup = setup();
    let session = session_id(&setup.records);
    let mut script = steps(&setup.records, "start", "normal");
    script.push(prompt_step(920, &session, "look"));
    script.push(update(&session, tool_call("call_read", "read", json!({ "filePath": "a.txt" }))));
    script.push(update(&session, tool_status("call_read", "completed")));
    script.push(update(&session, tool_call("call_search", "search", json!({ "pattern": "x" }))));
    script.push(update(&session, tool_status("call_search", "completed")));
    script.extend(finish_turn(920, &session));

    let (adapter, _spawner) = adapter(&setup, vec![script]);
    let (tx, mut rx) = mpsc::channel(256);
    let session_handle = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    started(&mut rx).await;
    session_handle.send("look", SendMode::default()).await.expect("send");
    let events = until(&mut rx, is_turn_end).await;
    assert_eq!(outcome_of(&events), Some(Outcome::Done), "{events:?}");
    assert!(errors_of(&events).is_empty(), "{:?}", errors_of(&events));
}

#[tokio::test]
async fn a_rule_that_allows_a_command_counts_as_asked() {
    let setup = setup();
    let session = session_id(&setup.records);
    let mut script = steps(&setup.records, "start", "normal");
    script.push(prompt_step(930, &session, "build"));
    script.push(update(&session, tool_call("call_build", "execute", json!({ "command": "make" }))));
    script.push(ask(530, &session, "call_build", "execute", json!({ "command": "make" })));
    // The engine allows the command; the adapter passes the request on and gives the agent the
    // one-time allow of the agent once the engine has answered.
    script.push(answered(530, "once"));
    script.push(update(&session, tool_status("call_build", "completed")));
    script.extend(finish_turn(930, &session));

    let (adapter, _spawner) = adapter(&setup, vec![script]);
    let (tx, mut rx) = mpsc::channel(256);
    let policy = Policy {
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Off,
        rules: vec![PolicyRule {
            action: Action::Command,
            pattern: "*".into(),
            effect: Effect::Allow,
        }],
    };
    let session_handle = adapter.open(spec(&setup.root, policy), tx).await.expect("open");
    started(&mut rx).await;
    session_handle.send("build", SendMode::default()).await.expect("send");
    // Nothing is decided by the adapter: the request stays open until the engine answers it.
    let waiting = until(&mut rx, is_request).await;
    let request = request_id(&waiting);
    assert!(!waiting.iter().any(|body| matches!(body, EventBody::RequestClosed { .. })));
    session_handle.answer(&request, allow_once()).await.expect("answered");
    let events = until(&mut rx, is_turn_end).await;
    assert_eq!(outcome_of(&events), Some(Outcome::Done), "{events:?}");
    assert!(errors_of(&events).is_empty(), "{:?}", errors_of(&events));
}

/// The id of the request in these events.
fn request_id(events: &[EventBody]) -> String {
    events
        .iter()
        .find_map(|body| match body {
            EventBody::Request(request) => Some(request.id.clone()),
            _ => None,
        })
        .expect("a request")
}

#[tokio::test]
async fn a_deny_rule_refuses_the_tool_without_asking_the_user() {
    let setup = setup();
    let session = session_id(&setup.records);
    let mut script = steps(&setup.records, "start", "normal");
    script.push(prompt_step(940, &session, "bad"));
    script.push(update(&session, tool_call("call_bad", "execute", json!({ "command": "curl x" }))));
    script.push(ask(540, &session, "call_bad", "execute", json!({ "command": "curl x" })));
    script.push(answered(540, "reject"));
    script.push(update(&session, tool_status("call_bad", "failed")));
    script.extend(finish_turn(940, &session));

    let (adapter, _spawner) = adapter(&setup, vec![script]);
    let (tx, mut rx) = mpsc::channel(256);
    let policy = Policy {
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Off,
        rules: vec![PolicyRule {
            action: Action::Command,
            pattern: "*".into(),
            effect: Effect::Deny,
        }],
    };
    let session_handle = adapter.open(spec(&setup.root, policy), tx).await.expect("open");
    started(&mut rx).await;
    session_handle.send("bad", SendMode::default()).await.expect("send");
    // The engine refuses the request; the adapter waits for that answer and does not refuse by itself.
    let waiting = until(&mut rx, is_request).await;
    let request = request_id(&waiting);
    assert!(!waiting.iter().any(|body| matches!(body, EventBody::RequestClosed { .. })));
    session_handle.answer(&request, reject()).await.expect("answered");
    let events = until(&mut rx, is_turn_end).await;
    assert!(
        events.iter().any(|body| matches!(body, EventBody::RequestClosed { .. })),
        "the request is closed with the engine's answer: {events:?}"
    );
    assert_eq!(outcome_of(&events), Some(Outcome::Done), "{events:?}");
    assert!(errors_of(&events).is_empty(), "{:?}", errors_of(&events));
}

#[tokio::test]
async fn a_read_only_antigravity_job_starts_without_asking_only_inside_the_sandbox() {
    let setup = setup();
    let read_only = Policy {
        access: Access::ReadOnly,
        network: yukioshi_agent_protocol::Network::Off,
        rules: Vec::new(),
    };
    let program = std::env::current_exe().expect("the test binary");

    // With the sandbox on, the job starts: the sandbox is what keeps it read-only.
    let spawner = FakeSpawner::new(vec![steps(&setup.records, "start", "permission")], None);
    let on = Launch::antigravity(program.clone(), Vec::new()).with_sandbox(true);
    let adapter = AcpAdapter::new(on, spawner.clone());
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, read_only.clone()), tx).await.expect("open");
    started(&mut rx).await;
    assert_eq!(spawner.scripts_left(), 0);

    // With the sandbox off, the same job is refused before any process starts.
    let spawner = FakeSpawner::new(vec![steps(&setup.records, "start", "permission")], None);
    let off = Launch::antigravity(program, Vec::new());
    let adapter = AcpAdapter::new(off, spawner.clone());
    let (tx, _rx) = mpsc::channel(64);
    let refused = adapter.open(spec(&setup.root, read_only), tx).await.err();
    assert!(
        matches!(refused, Some(yukioshi_agent_protocol::AgentError::Unsupported(why)) if why.contains("sandbox")),
        "{refused:?}"
    );
    assert_eq!(spawner.scripts_left(), 1, "no process may start for a refused job");
}

/// The sandbox setting is read at each open, so a change applies to the next session only.
#[tokio::test]
async fn a_live_sandbox_setting_decides_each_open() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let setup = setup();
    let read_only = Policy {
        access: Access::ReadOnly,
        network: yukioshi_agent_protocol::Network::Off,
        rules: Vec::new(),
    };
    let program = std::env::current_exe().expect("the test binary");
    let on = Arc::new(AtomicBool::new(true));
    let live = {
        let on = on.clone();
        Arc::new(move || on.load(Ordering::SeqCst))
    };
    let spawner = FakeSpawner::new(vec![steps(&setup.records, "start", "permission")], None);
    let launch = Launch::antigravity(program.clone(), Vec::new()).with_sandbox(false);
    let adapter = AcpAdapter::new(launch, spawner.clone()).with_live_sandbox(live);
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, read_only.clone()), tx).await.expect("open");
    started(&mut rx).await;

    // Turned off after the first open: the next open is refused, with the sandbox named.
    on.store(false, Ordering::SeqCst);
    let (tx, _rx) = mpsc::channel(64);
    let refused = adapter.open(spec(&setup.root, read_only), tx).await.err();
    assert!(
        matches!(refused, Some(yukioshi_agent_protocol::AgentError::Unsupported(why)) if why.contains("sandbox")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_job_is_told_once_which_opencode_tools_are_denied() {
    let setup = setup();
    let (adapter, _spawner) = adapter(&setup, vec![steps(&setup.records, "start", "normal")]);
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    // The session starts first; the notice is the next event, and nothing else is sent before a turn.
    started(&mut rx).await;
    let body = next(&mut rx).await;
    let EventBody::Notice { text, .. } = body else { panic!("a notice, got {body:?}") };
    assert!(text.contains("without the subagent, execute and websearch"), "{text}");
    assert!(timeout_no_event(&mut rx).await, "the notice is said once");
}

/// True when no event comes within a short time.
async fn timeout_no_event(rx: &mut mpsc::Receiver<AdapterEvent>) -> bool {
    tokio::time::timeout(Duration::from_millis(300), rx.recv()).await.is_err()
}
