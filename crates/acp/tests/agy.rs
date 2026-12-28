//! Replays recorded sessions of `agy acp` (`fixtures/agy/session.jsonl`) and live `agy usage`
//! output (`fixtures/agy/live-usage.tsv`) through the ACP adapter.

#[allow(dead_code)]
mod fake_agent;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;
use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_protocol::{
    Access, Action, Adapter, AdapterEvent, AgentError, Answer, ChildIo, Decision, Effect,
    EventBody, Level, Outcome, Policy, PolicyRule, ProcessSpec, Request, RequestKind, Scope,
    SendMode, SessionSpec, Spawner, Tokens, ToolStatus,
};

use fake_agent::{FakeSpawner, Record, Step, position_of, recorded_session_id, steps};

const WAIT: Duration = Duration::from_secs(5);

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    records: Vec<Record>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agy/session.jsonl");
    let records = fake_agent::load(&path, &root.to_string_lossy());
    Setup { _dir: dir, root, records }
}

fn antigravity(
    asks: bool,
    processes: Vec<Vec<Step>>,
    usage: Option<String>,
) -> (AcpAdapter, Arc<FakeSpawner>) {
    let spawner = FakeSpawner::new(processes, usage);
    let program = std::env::current_exe().expect("the test binary");
    let mut launch = Launch::antigravity(program, Vec::new());
    launch.asks_before_actions = asks;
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

/// The default policy with no network: this agent has no network limit of its own, so the tests
/// that do not use the network leave it off.
fn no_network() -> Policy {
    Policy { network: yukioshi_agent_protocol::Network::Off, ..Policy::default() }
}

fn allow_everything() -> Policy {
    let rules = [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
        .into_iter()
        .map(|action| PolicyRule { action, pattern: "*".into(), effect: Effect::Allow })
        .collect();
    Policy { access: Access::Full, network: yukioshi_agent_protocol::Network::Full, rules }
}

fn allow_once() -> Answer {
    Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None }
}

fn reject_once() -> Answer {
    Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None }
}

/// Builds the `start` sequence from the recording, keeping only the `session/set_config_option`
/// steps that `AcpAdapter` actually sends for (`asks`, `has_model`).
fn start_steps(records: &[Record], asks: bool, has_model: bool) -> Vec<Step> {
    let mut script = steps(records, "start", "normal");
    if !has_model {
        let at = script.iter().position(|step| {
            matches!(step, Step::Expect { msg, .. } if msg.pointer("/params/configId") == Some(&json!("model")))
        });
        if let Some(idx) = at {
            script.drain(idx..=idx + 1);
        }
    }
    if !asks {
        let at = script.iter().position(|step| {
            matches!(step, Step::Expect { msg, .. } if msg.pointer("/params/configId") == Some(&json!("mode")))
        });
        if let Some(idx) = at {
            script.drain(idx..=idx + 1);
        }
    }
    script
}

/// Minimal `initialize` + `session/new` from the recording, without any `set_config_option`.
fn handshake_steps(records: &[Record]) -> Vec<Step> {
    start_steps(records, false, false)
}

async fn next(rx: &mut mpsc::Receiver<AdapterEvent>) -> EventBody {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("an event within 5 seconds")
        .expect("the event stream is open")
        .body
}

async fn until_turn_end(rx: &mut mpsc::Receiver<AdapterEvent>) -> Vec<EventBody> {
    let mut seen = Vec::new();
    loop {
        let body = next(rx).await;
        let done = matches!(body, EventBody::TurnEnd(_));
        seen.push(body);
        if done {
            return seen;
        }
    }
}

async fn until_request(rx: &mut mpsc::Receiver<AdapterEvent>) -> (Vec<EventBody>, Request) {
    let mut seen = Vec::new();
    loop {
        let body = next(rx).await;
        if let EventBody::Request(request) = &body {
            let request = request.clone();
            seen.push(body);
            return (seen, request);
        }
        seen.push(body);
    }
}

fn outcome_of(events: &[EventBody]) -> Option<Outcome> {
    events.iter().find_map(|body| match body {
        EventBody::TurnEnd(end) => Some(end.outcome),
        _ => None,
    })
}

fn assert_script_kept(spawner: &FakeSpawner) {
    assert!(
        spawner.problems().is_empty(),
        "the backend broke the script: {:?}",
        spawner.problems()
    );
}

struct RecordingSpawner {
    inner: Arc<FakeSpawner>,
    seen: Mutex<Vec<ProcessSpec>>,
}

#[async_trait]
impl Spawner for RecordingSpawner {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        self.seen.lock().expect("seen").push(spec.clone());
        self.inner.spawn(spec).await
    }
}

#[tokio::test]
async fn agy_initialize_reports_real_capabilities_and_resume_support() {
    let setup = setup();
    let (adapter, spawner) = antigravity(false, vec![handshake_steps(&setup.records)], None);
    let info = adapter.probe().await.expect("probe");
    assert!(info.problem.is_none(), "{:?}", info.problem);
    assert!(info.abilities.resume, "real agy initialize advertises loadSession and resume");
    assert!(!info.abilities.steer);
    assert!(!info.abilities.output_schema);
    assert!(!info.abilities.permission_requests);
    assert!(info.abilities.usage);
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_session_new_lists_models_and_sets_model_config_option() {
    let setup = setup();
    let script = start_steps(&setup.records, true, true);
    let (adapter, spawner) = antigravity(true, vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let mut s = spec(&setup.root, no_network());
    s.model = Some("gemini-helium".into());

    let _session = adapter.open(s, tx).await.expect("open");
    let started = next(&mut rx).await;
    assert!(
        matches!(
            started,
            EventBody::Started {
                native_session_id: Some(ref id),
                model: Some(ref model),
            } if id == "agy-session-1" && model == "gemini-helium"
        ),
        "got {started:?}"
    );

    let info = adapter.probe().await.expect("probe");
    let ids: Vec<&str> = info.models.iter().map(|m| m.id.as_str()).collect();
    for expected in [
        "gemini-4-neon",
        "gemini-4-carbon",
        "gemini-helium",
        "gemini-4-hydrogen",
        "gemini-pro-orchestrator-neon",
        "gemini-pro-orchestrator",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
    ] {
        assert!(ids.contains(&expected), "missing model {expected} in {ids:?}");
    }
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_normal_turn_streams_thought_text_tools_and_message() {
    let setup = setup();
    let mut script = handshake_steps(&setup.records);
    script.extend(steps(&setup.records, "normal", "tools"));
    script.extend(steps(&setup.records, "tools", "cancel"));
    let (adapter, spawner) = antigravity(false, vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("Reply with the single word: done", SendMode::default()).await.expect("send");
    let normal_events = until_turn_end(&mut rx).await;
    // The task text goes over the connection, which the script checked; no argument carries it.
    let arguments = spawner.arguments();
    assert!(arguments.iter().flatten().all(|arg| !arg.to_string_lossy().contains("single word")));
    assert_eq!(arguments[0], vec!["acp", "--sandbox"]);
    assert!(normal_events.iter().any(|e| matches!(e, EventBody::Thinking { .. })));
    assert!(
        normal_events.iter().any(|e| matches!(e, EventBody::Text { delta } if delta == "done"))
    );
    assert!(
        normal_events.iter().any(|e| matches!(e, EventBody::Message { text } if text == "done"))
    );
    assert!(
        normal_events
            .iter()
            .any(|e| matches!(e, EventBody::Tokens(Tokens { input: 27078, output: 280, .. })))
    );
    assert_eq!(outcome_of(&normal_events), Some(Outcome::Done));

    session.send("Use tools", SendMode::default()).await.expect("send");
    let tool_events = until_turn_end(&mut rx).await;
    assert!(tool_events.iter().any(
        |e| matches!(e, EventBody::Tool(t) if t.name == "edit" && t.status == ToolStatus::Done)
    ));
    assert!(tool_events.iter().any(
        |e| matches!(e, EventBody::Tool(t) if t.name == "read" && t.status == ToolStatus::Done)
    ));
    assert!(tool_events.iter().any(
        |e| matches!(e, EventBody::Tool(t) if t.name == "execute" && t.status == ToolStatus::Done)
    ));
    assert!(
        tool_events.iter().any(
            |e| matches!(e, EventBody::FileChange(c) if c.path == setup.root.join("note.txt"))
        ),
        "tool_events={tool_events:?}"
    );
    assert!(tool_events.iter().any(|e| matches!(e, EventBody::Message { text } if text == "done")));
    assert!(
        tool_events
            .iter()
            .any(|e| matches!(e, EventBody::Tokens(Tokens { input: 59452, output: 1163, .. })))
    );
    assert_eq!(outcome_of(&tool_events), Some(Outcome::Done));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_permission_request_shape_and_allow_or_reject() {
    let setup = setup();
    // Allow path using the recorded PreToolUse `force_ask` permission request.
    let mut allow_script = start_steps(&setup.records, true, false);
    allow_script.extend(steps(&setup.records, "permission", "permission_cancel"));

    // Reject path: replace the recorded allow answer with deny and fail the tool call.
    let mut reject_script = start_steps(&setup.records, true, false);
    let perm_steps = steps(&setup.records, "permission", "permission_cancel");
    let until_perm = position_of(&perm_steps, "session/request_permission");
    reject_script.extend(perm_steps[..=until_perm].iter().cloned());
    reject_script.push(Step::Expect {
        msg: json!({
            "jsonrpc": "2.0",
            "id": "1",
            "result": { "outcome": { "outcome": "selected", "optionId": "deny" } }
        }),
        strict: true,
    });
    reject_script.push(Step::Emit(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "result": { "stopReason": "end_turn" }
    })));

    let (adapter, spawner) = antigravity(true, vec![allow_script, reject_script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("Run command: echo hi", SendMode::default()).await.expect("send");
    let (mut events, request) = until_request(&mut rx).await;
    assert_eq!(request.kind, RequestKind::Permission);
    assert_eq!(request.action, Some(Action::Command));
    assert_eq!(request.title, "echo hi");
    assert_eq!(request.target.as_deref(), Some("echo hi"));
    session.answer(&request.id, allow_once()).await.expect("allow");
    events.extend(until_turn_end(&mut rx).await);
    assert!(events.iter().any(|e| matches!(e, EventBody::RequestClosed { .. })));
    assert!(events.iter().any(|e| matches!(e, EventBody::Message { text } if text == "ok")));
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    session.close(Duration::from_secs(1)).await.expect("close");

    // Second session checks reject_once selects `optionId: "deny"`.
    let (tx2, mut rx2) = mpsc::channel(64);
    let (adapter2, spawner2) = antigravity(
        true,
        vec![{
            let mut s = start_steps(&setup.records, true, false);
            let ps = steps(&setup.records, "permission", "permission_cancel");
            let u = position_of(&ps, "session/request_permission");
            s.extend(ps[..=u].iter().cloned());
            s.push(Step::Expect {
                msg: json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": { "outcome": { "outcome": "selected", "optionId": "deny" } }
                }),
                strict: true,
            });
            s.push(Step::Emit(json!({
                "jsonrpc": "2.0",
                "id": 4,
                "result": { "stopReason": "end_turn" }
            })));
            s
        }],
        None,
    );
    let _ = spawner;
    let session2 = adapter2.open(spec(&setup.root, no_network()), tx2).await.expect("open2");
    assert!(matches!(next(&mut rx2).await, EventBody::Started { .. }));
    session2.send("Run command: echo hi", SendMode::default()).await.expect("send2");
    let (_, req2) = until_request(&mut rx2).await;
    session2.answer(&req2.id, reject_once()).await.expect("deny");
    let end2 = until_turn_end(&mut rx2).await;
    assert_eq!(outcome_of(&end2), Some(Outcome::Done));
    assert_script_kept(&spawner2);
}

#[tokio::test]
async fn agy_handles_file_and_terminal_capabilities_without_unsupported_calls() {
    let setup = setup();
    let mut script = handshake_steps(&setup.records);
    let sid = recorded_session_id(&setup.records);
    // Confirm the backend sends fs.readTextFile=true, fs.writeTextFile=false, terminal=false.
    if let Step::Expect { msg, .. } = &script[0] {
        assert_eq!(
            msg.pointer("/params/clientCapabilities"),
            Some(&json!({
                "fs": { "readTextFile": true, "writeTextFile": false },
                "terminal": false
            }))
        );
    } else {
        panic!("first step must be initialize");
    }
    // Replay the real tools turn (which uses internal write_file/read_file/run_command and never
    // sends fs/* or terminal/*), plus verify unexpected fs/write_text_file and terminal/create
    // calls get -32601.
    let mut tools = steps(&setup.records, "tools", "cancel");
    let resp_idx = tools.len() - 1;
    tools.insert(
        resp_idx,
        Step::Emit(json!({
            "jsonrpc": "2.0", "id": 91, "method": "fs/write_text_file",
            "params": { "sessionId": sid, "path": setup.root.join("x.txt"), "content": "x" }
        })),
    );
    tools.insert(
        resp_idx + 1,
        Step::Expect {
            msg: json!({
                "jsonrpc": "2.0", "id": 91,
                "error": { "code": -32601, "message": "writing files through the protocol is off" }
            }),
            strict: false,
        },
    );
    tools.insert(
        resp_idx + 2,
        Step::Emit(json!({
            "jsonrpc": "2.0", "id": 92, "method": "terminal/create",
            "params": { "sessionId": sid, "command": "echo hi" }
        })),
    );
    tools.insert(
        resp_idx + 3,
        Step::Expect {
            msg: json!({
                "jsonrpc": "2.0", "id": 92,
                "error": { "code": -32601, "message": "terminals are off" }
            }),
            strict: false,
        },
    );
    script.extend(tools);

    let (adapter, spawner) = antigravity(false, vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));
    session.send("Use tools", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    assert!(
        events.iter().any(|e| matches!(
            e,
            EventBody::Notice { level: Level::Info, text } if text.contains("terminal/create")
        )),
        "events={events:?} problems={:?}",
        spawner.problems()
    );
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_cancel_interrupts_running_turn_and_open_requests() {
    let setup = setup();
    // 1. Cancel a running turn.
    let mut script1 = handshake_steps(&setup.records);
    script1.extend(steps(&setup.records, "cancel", "permission"));
    let (adapter1, spawner1) = antigravity(false, vec![script1], None);
    let (tx1, mut rx1) = mpsc::channel(64);
    let session1 = adapter1.open(spec(&setup.root, allow_everything()), tx1).await.expect("open1");
    assert!(matches!(next(&mut rx1).await, EventBody::Started { .. }));
    session1.send("Write a 400 word essay", SendMode::default()).await.expect("send1");
    assert!(matches!(next(&mut rx1).await, EventBody::Thinking { .. }));
    session1.interrupt().await.expect("interrupt1");
    let events1 = until_turn_end(&mut rx1).await;
    assert_eq!(outcome_of(&events1), Some(Outcome::Interrupted));
    assert_script_kept(&spawner1);

    // 2. Cancel while session/request_permission is open.
    let mut script2 = start_steps(&setup.records, true, false);
    let mut perm_cancel = steps(&setup.records, "permission_cancel", "load");
    let cancel_at = position_of(&perm_cancel, "session/cancel");
    perm_cancel.insert(
        cancel_at + 1,
        Step::Expect {
            msg: json!({
                "jsonrpc": "2.0",
                "id": "1",
                "result": { "outcome": { "outcome": "cancelled" } }
            }),
            strict: true,
        },
    );
    script2.extend(perm_cancel);
    let (adapter2, spawner2) = antigravity(true, vec![script2], None);
    let (tx2, mut rx2) = mpsc::channel(64);
    let session2 = adapter2.open(spec(&setup.root, no_network()), tx2).await.expect("open2");
    assert!(matches!(next(&mut rx2).await, EventBody::Started { .. }));
    session2.send("Run command: echo bye", SendMode::default()).await.expect("send2");
    let (mut events2, _req) = until_request(&mut rx2).await;
    session2.interrupt().await.expect("interrupt2");
    events2.extend(until_turn_end(&mut rx2).await);
    assert_eq!(outcome_of(&events2), Some(Outcome::Interrupted));
    assert!(
        events2.iter().any(|e| matches!(e, EventBody::Tool(t) if t.status == ToolStatus::Failed))
    );
    assert_script_kept(&spawner2);
}

#[tokio::test]
async fn agy_load_or_resume_replays_session_and_maps_unknown_session_error() {
    let setup = setup();
    let sid = recorded_session_id(&setup.records);

    // 1. Real session/load replays history before Started, then runs a turn.
    let mut load_script = handshake_steps(&setup.records)[..2].to_vec();
    load_script.extend(steps(&setup.records, "load", "resume"));
    load_script.extend(steps(&setup.records, "normal", "tools"));
    let (adapter, spawner) = antigravity(false, vec![load_script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let mut s = spec(&setup.root, allow_everything());
    s.resume = Some(sid.clone());
    let session = adapter
        .open(s, tx)
        .await
        .unwrap_or_else(|e| panic!("open resume: {e:?}; problems={:?}", spawner.problems()));
    let mut replayed = Vec::new();
    let started = loop {
        match next(&mut rx).await {
            EventBody::Started { native_session_id, .. } => break native_session_id,
            other => replayed.push(other),
        }
    };
    assert_eq!(started.as_deref(), Some(sid.as_str()));
    // The job already has the history, so the replay is not forwarded again.
    assert!(replayed.is_empty(), "the replayed history was forwarded: {replayed:?}");
    session.send("Reply with the single word: done", SendMode::default()).await.expect("send");
    assert_eq!(outcome_of(&until_turn_end(&mut rx).await), Some(Outcome::Done));
    assert_script_kept(&spawner);

    // 2. An unknown session id returns -32002, which means the session is gone.
    let mut err_script = handshake_steps(&setup.records)[..2].to_vec();
    err_script.extend(steps(&setup.records, "load_unknown", "end"));
    let (adapter2, spawner2) = antigravity(false, vec![err_script], None);
    let (tx2, _rx2) = mpsc::channel(16);
    let mut s2 = spec(&setup.root, allow_everything());
    s2.resume = Some("nonexistent-session-id".into());
    let err = adapter2.open(s2, tx2).await.err();
    assert!(
        matches!(&err, Some(AgentError::SessionGone(id)) if id == "nonexistent-session-id"),
        "got {err:?}"
    );
    assert_script_kept(&spawner2);
}

#[tokio::test]
async fn agy_auth_required_error_maps_to_signed_out() {
    let setup = setup();
    let mut script = handshake_steps(&setup.records)[..2].to_vec();
    script.push(Step::Expect {
        msg: json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "session/new",
            "params": { "cwd": setup.root, "mcpServers": [] }
        }),
        strict: false,
    });
    script.push(Step::Emit(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": { "code": -32000, "message": "Authentication required" }
    })));
    let (adapter, spawner) = antigravity(false, vec![script], None);
    let (tx, _rx) = mpsc::channel(8);
    let err = adapter.open(spec(&setup.root, allow_everything()), tx).await.err();
    assert!(
        matches!(err, Some(AgentError::SignedOut(ref msg)) if msg.starts_with("Authentication required") && msg.contains("Sign in")),
        "got {err:?}"
    );
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_elicitation_behavior_when_unadvertised() {
    let setup = setup();
    let sid = recorded_session_id(&setup.records);
    let mut script = handshake_steps(&setup.records);
    if let Step::Expect { msg, .. } = &script[0] {
        assert!(msg.pointer("/params/clientCapabilities/elicitation").is_none());
    }
    // Live agy did not emit elicitation/create when elicitation was unadvertised; it emitted
    // an `ask_question` tool call (`kind: "other"`).
    script.push(Step::Expect {
        msg: json!({
            "jsonrpc": "2.0", "id": 4, "method": "session/prompt",
            "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "Ask A or B" }] }
        }),
        strict: false,
    });
    script.push(Step::Emit(json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call_ask_1",
                "name": "ask_question",
                "kind": "other",
                "status": "completed",
                "title": "Run ask_question",
                "rawInput": { "questions": [{ "is_multi_select": false, "options": ["A", "B"], "question": "Which option?" }] }
            }
        }
    })));
    script.push(Step::Emit(json!({
        "jsonrpc": "2.0", "id": 4, "result": { "stopReason": "end_turn" }
    })));

    let (adapter, spawner) = antigravity(false, vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));
    session.send("Ask A or B", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    assert!(!events.iter().any(|e| matches!(e, EventBody::Request(_))));
    assert!(
        events.iter().any(|e| matches!(e, EventBody::Tool(t) if t.name == "other")),
        "events={events:?} problems={:?}",
        spawner.problems()
    );
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_eof_exits_and_reopens_session() {
    let setup = setup();
    let mut first = handshake_steps(&setup.records);
    let mut normal = steps(&setup.records, "normal", "tools");
    normal.pop();
    first.extend(normal);
    first.push(Step::Close);

    let mut second = handshake_steps(&setup.records)[..2].to_vec();
    second.extend(steps(&setup.records, "load", "resume"));
    second.extend(steps(&setup.records, "normal", "tools"));

    let (adapter, spawner) = antigravity(false, vec![first, second], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("Reply with the single word: done", SendMode::default()).await.expect("send1");
    // The exit alone ends the turn, so the engine restarts the job: no failed turn comes before it.
    let mut seen = Vec::new();
    loop {
        let body = next(&mut rx).await;
        let exited = matches!(body, EventBody::Exit { .. });
        seen.push(body);
        if exited {
            break;
        }
    }
    assert_eq!(outcome_of(&seen), None);

    session.send("Reply with the single word: done", SendMode::default()).await.expect("send2");
    let events2 = until_turn_end(&mut rx).await;
    assert!(events2.iter().any(|e| matches!(
        e,
        EventBody::Started { native_session_id: Some(id), .. } if id == "agy-session-1"
    )));
    assert_eq!(outcome_of(&events2), Some(Outcome::Done));
    assert_eq!(spawner.scripts_left(), 0);
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_live_usage_matches_recorded_model_ids() {
    let setup = setup();
    let live_usage = include_str!("fixtures/agy/live-usage.tsv").to_string();
    let (adapter, spawner) =
        antigravity(false, vec![handshake_steps(&setup.records)], Some(live_usage));
    let (tx, mut rx) = mpsc::channel(32);
    let _session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    let report = adapter.usage().await.expect("usage");
    assert_eq!(report.source, "agy usage");
    assert!(report.note.is_none());

    // 6 Gemini models * 2 windows + 2 Claude models * 2 windows = 16 windows.
    assert_eq!(report.windows.len(), 16, "{:?}", report.windows);
    for gemini_id in [
        "gemini-4-neon",
        "gemini-4-carbon",
        "gemini-helium",
        "gemini-4-hydrogen",
        "gemini-pro-orchestrator-neon",
        "gemini-pro-orchestrator",
    ] {
        assert!(report.windows.iter().any(|w| {
            w.model.as_deref() == Some(gemini_id) && w.name == "week" && w.percent_left == 43.0
        }));
        assert!(report.windows.iter().any(|w| {
            w.model.as_deref() == Some(gemini_id) && w.name == "5 hours" && w.percent_left == 78.0
        }));
    }
    for claude_id in ["claude-opus-5-5", "claude-sonnet-5-5"] {
        assert!(report.windows.iter().any(|w| {
            w.model.as_deref() == Some(claude_id) && w.name == "week" && w.percent_left == 99.0
        }));
        assert!(report.windows.iter().any(|w| {
            w.model.as_deref() == Some(claude_id)
                && w.name == "5 hours"
                && w.percent_left == 100.0
                && w.resets_at.is_none()
        }));
    }
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn agy_launch_passes_sandbox_flag() {
    let setup = setup();
    let inner = FakeSpawner::new(vec![handshake_steps(&setup.records)], None);
    let spawner = Arc::new(RecordingSpawner { inner, seen: Mutex::new(Vec::new()) });
    let program = std::env::current_exe().expect("the test binary");
    let launch = Launch::antigravity(program, vec!["TEST_SECRET".into()]);
    let adapter = AcpAdapter::new(launch, spawner.clone());

    let (tx, mut rx) = mpsc::channel(32);
    let _session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    let seen = spawner.seen.lock().expect("seen");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].args, vec!["acp", "--sandbox"]);
    assert_eq!(seen[0].env_remove, vec!["TEST_SECRET"]);
}

#[tokio::test]
async fn agy_quota_error_maps_to_limit_outcome() {
    let setup = setup();
    let sid = recorded_session_id(&setup.records);
    let mut script = handshake_steps(&setup.records);
    script.push(Step::Expect {
        msg: json!({
            "jsonrpc": "2.0", "id": 4, "method": "session/prompt",
            "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "hello" }] }
        }),
        strict: false,
    });
    script.push(Step::Emit(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "error": { "code": -32603, "message": "Model quota limit reached; try again later" }
    })));

    let (adapter, spawner) = antigravity(false, vec![script], None);
    let (tx, mut rx) = mpsc::channel(32);
    let session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("hello", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    assert_eq!(
        outcome_of(&events),
        Some(Outcome::Limit),
        "events={events:?} problems={:?}",
        spawner.problems()
    );
    assert_script_kept(&spawner);
}
