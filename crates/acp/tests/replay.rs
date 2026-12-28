//! Replays the recorded sessions of `opencode acp` (fixtures/opencode/session.jsonl) through the
//! adapter, with the fake agent in `fake_agent`. The recording has these parts, in order:
//! start, normal, permission, cancel, load, after_load.

mod fake_agent;

use std::{path::Path, path::PathBuf, sync::Arc, time::Duration};

use serde_json::{Value, json};
use tokio::sync::mpsc;
use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_protocol::{
    Access, Action, Adapter, AdapterEvent, AgentError, Answer, ChildIo, Decision, Effect,
    EventBody, Level, Outcome, Policy, PolicyRule, ProcessSpec, Request, RequestKind, ResumeAs,
    Scope, SendMode, SessionSpec, Spawner, Tokens, ToolStatus,
};

use fake_agent::{FakeSpawner, Record, Step, position_of, recorded_session_id, steps};

const WAIT: Duration = Duration::from_secs(5);

/// A temporary working folder, and the recording placed in it.
struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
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
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/opencode/session.jsonl");
    let records = fake_agent::load(&path, &root.to_string_lossy());
    Setup { _dir: dir, root, records }
}

fn adapter(processes: Vec<Vec<Step>>, usage: Option<String>) -> (AcpAdapter, Arc<FakeSpawner>) {
    let spawner = FakeSpawner::new(processes, usage);
    let program = std::env::current_exe().expect("the test binary");
    // The recorded session was taken with asks on. Production refuses restricted OpenCode jobs
    // until a real run proves the ask, so the replays turn it on to test the recorded protocol.
    let launch = Launch { asks_before_actions: true, ..Launch::opencode(program, Vec::new()) };
    let adapter = AcpAdapter::new(launch, spawner.clone());
    (adapter, spawner)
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

async fn next(rx: &mut mpsc::Receiver<AdapterEvent>) -> EventBody {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("an event within 5 seconds")
        .expect("the event stream is open")
        .body
}

/// Collects events up to and including the end of the turn.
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

/// Collects events up to and including the first request.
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

fn allow_once() -> Answer {
    Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None }
}

/// The recorded normal turn, then the recorded permission turn.
fn normal_then_permission(records: &[Record]) -> Vec<Step> {
    let mut script = steps(records, "start", "permission");
    script.extend(steps(records, "permission", "cancel"));
    script
}

/// The recorded turns with extra steps put right after the first prompt.
fn with_steps_after_prompt(records: &[Record], extra: Vec<Step>) -> Vec<Step> {
    let mut script = steps(records, "start", "permission");
    let at = position_of(&script, "session/prompt") + 1;
    for (offset, step) in extra.into_iter().enumerate() {
        script.insert(at + offset, step);
    }
    script
}

fn antigravity(asks: bool, processes: Vec<Vec<Step>>) -> (AcpAdapter, Arc<FakeSpawner>) {
    let spawner = FakeSpawner::new(processes, None);
    let program = std::env::current_exe().expect("the test binary");
    let mut launch = Launch::antigravity(program, Vec::new());
    launch.asks_before_actions = asks;
    (AcpAdapter::new(launch, spawner.clone()), spawner)
}

/// Full access, network on, and an allow-everything rule for commands, edits and network.
fn allow_everything() -> Policy {
    let rules = [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
        .into_iter()
        .map(|action| PolicyRule { action, pattern: "*".into(), effect: Effect::Allow })
        .collect();
    Policy { access: Access::Full, network: yukioshi_agent_protocol::Network::Full, rules }
}

/// The recorded start, where the session answer offers the `mode` option with the `offered` values,
/// the first one current (it replaces the recorded OpenCode mode option). When `answered` is given, a change of `mode` to `default` follows, and
/// the agent answers with `answered` as the value now shown.
fn with_modes(records: &[Record], offered: &[&str], answered: Option<&str>) -> Vec<Step> {
    let mut script = steps(records, "start", "permission");
    let at = script
        .iter()
        .position(
            |step| matches!(step, Step::Emit(msg) if msg.pointer("/result/sessionId").is_some()),
        )
        .expect("the recorded session answer");
    let values: Vec<Value> = offered.iter().map(|id| json!({ "value": id, "name": id })).collect();
    let mode = json!({
        "id": "mode", "name": "Mode", "type": "select",
        "currentValue": offered[0], "options": values
    });
    if let Step::Emit(msg) = &mut script[at] {
        let options = msg["result"]["configOptions"].as_array_mut().expect("the recorded options");
        options.retain(|option| option["id"] != "mode");
        options.push(mode);
    }
    if let Some(answered) = answered {
        let session = recorded_session_id(records);
        let request = json!({
            "jsonrpc": "2.0", "id": 900, "method": "session/set_config_option",
            "params": { "sessionId": session, "configId": "mode", "value": "default" }
        });
        script.insert(at + 1, Step::Expect { msg: request, strict: false });
        let shown = json!({ "id": "mode", "currentValue": answered });
        let answer = json!({ "jsonrpc": "2.0", "id": 900, "result": { "configOptions": [shown] } });
        script.insert(at + 2, Step::Emit(answer));
    }
    script
}

/// The recorded turns, with the usage of each prompt answer set to the given numbers.
fn with_prompt_usage(records: &[Record], input: u64, output: u64) -> Vec<Step> {
    let mut script = steps(records, "start", "permission");
    for step in &mut script {
        if let Step::Emit(msg) = step
            && msg.pointer("/result/stopReason").is_some()
        {
            msg["result"]["usage"] = json!({ "inputTokens": input, "outputTokens": output });
        }
    }
    script
}

#[tokio::test]
async fn a_normal_turn_streams_text_and_ends_done() {
    let setup = setup();
    let (adapter, spawner) = adapter(vec![steps(&setup.records, "start", "permission")], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { native_session_id: Some(_), .. }));

    session.send("hello", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    let text: String = events
        .iter()
        .filter_map(|body| match body {
            EventBody::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains("Hello"), "text was {text:?}");
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    assert!(session.native_session_id().is_some());
    assert_script_kept(&spawner);
    // The task text went over the connection (the script checked it there), never as an argument.
    let arguments = spawner.arguments();
    assert!(arguments.iter().flatten().all(|arg| !arg.to_string_lossy().contains("hello")));
}

#[tokio::test]
async fn the_agent_is_asked_for_its_abilities() {
    let setup = setup();
    let (adapter, _spawner) = adapter(vec![steps(&setup.records, "start", "permission")], None);
    let (tx, _rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let info = adapter.probe().await.expect("probe");
    assert!(info.problem.is_none(), "{:?}", info.problem);
    assert!(info.abilities.resume, "the recording's initialize offers loadSession");
    assert!(!info.abilities.steer, "ACP has no steering the backend can rely on");
    assert!(!info.abilities.output_schema);
    assert!(!info.abilities.usage, "OpenCode reports no quota");
    assert!(info.models.iter().any(|model| model.id == "fake/fake-model"));
}

#[tokio::test]
async fn a_permission_request_is_answered_by_the_user() {
    let setup = setup();
    let (adapter, spawner) = adapter(vec![normal_then_permission(&setup.records)], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    until_turn_end(&mut rx).await;

    session.send("write hello.txt", SendMode::default()).await.expect("send");
    let (mut events, request) = until_request(&mut rx).await;
    assert_eq!(request.kind, RequestKind::Permission);
    assert_eq!(request.action, Some(Action::Edit));
    assert!(
        request.target.as_deref().is_some_and(|target| target.ends_with("hello.txt")),
        "{:?}",
        request.target
    );
    session.answer(&request.id, allow_once()).await.expect("answer");

    events.extend(until_turn_end(&mut rx).await);
    assert!(events.iter().any(|body| matches!(body, EventBody::RequestClosed { .. })));
    assert!(
        events
            .iter()
            .any(|body| matches!(body, EventBody::Tool(tool) if tool.status == ToolStatus::Done))
    );
    let changed: Vec<String> = events
        .iter()
        .filter_map(|body| match body {
            EventBody::FileChange(change) => Some(change.path.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(changed, vec!["hello.txt".to_string()]);
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn a_rule_answers_the_permission_without_asking() {
    let setup = setup();
    let (adapter, spawner) = adapter(vec![normal_then_permission(&setup.records)], None);
    let policy = Policy {
        rules: vec![PolicyRule {
            action: Action::Edit,
            pattern: "*".into(),
            effect: Effect::Allow,
        }],
        ..no_network()
    };
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, policy), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    until_turn_end(&mut rx).await;

    session.send("write hello.txt", SendMode::default()).await.expect("send");
    // The engine decides the request, not the adapter: it stays open until the engine answers.
    let mut events = Vec::new();
    let request = loop {
        let body = next(&mut rx).await;
        let asked = match &body {
            EventBody::Request(request) => Some(request.clone()),
            _ => None,
        };
        events.push(body);
        if let Some(request) = asked {
            break request;
        }
    };
    assert!(
        !events.iter().any(|body| matches!(body, EventBody::RequestClosed { .. })),
        "the adapter must not close the request itself"
    );
    let allow = Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None };
    session.answer(&request.id, allow).await.expect("the engine answers");
    events.extend(until_turn_end(&mut rx).await);
    let closed = events
        .iter()
        .any(|body| matches!(body, EventBody::RequestClosed { id, answer: Some(_) } if *id == request.id));
    assert!(closed, "the request is closed with the engine's answer");
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn cancel_ends_the_running_turn() {
    let setup = setup();
    let mut script = steps(&setup.records, "start", "permission");
    script.extend(steps(&setup.records, "cancel", "load"));
    let (adapter, spawner) = adapter(vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    until_turn_end(&mut rx).await;

    session.send("slow", SendMode::default()).await.expect("send");
    assert!(matches!(next(&mut rx).await, EventBody::Text { .. }));
    session.interrupt().await.expect("interrupt");
    let events = until_turn_end(&mut rx).await;
    assert_eq!(outcome_of(&events), Some(Outcome::Interrupted));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn a_request_nobody_answers_stays_open_until_cancel() {
    let setup = setup();
    let mut script = steps(&setup.records, "start", "permission");
    let turn = steps(&setup.records, "permission", "cancel");
    let until = position_of(&turn, "session/request_permission");
    script.extend(turn[..=until].iter().cloned());
    script.push(Step::Expect {
        msg: json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session_of(&setup) } }),
        strict: false,
    });
    script.push(Step::Expect {
        msg: json!({ "jsonrpc": "2.0", "id": 0, "result": { "outcome": { "outcome": "cancelled" } } }),
        strict: true,
    });
    script.push(Step::Emit(
        json!({ "jsonrpc": "2.0", "id": 3, "result": { "stopReason": "cancelled" } }),
    ));
    let (adapter, spawner) = adapter(vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    until_turn_end(&mut rx).await;

    session.send("write hello.txt", SendMode::default()).await.expect("send");
    let (mut events, _request) = until_request(&mut rx).await;
    let quiet = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await;
    assert!(quiet.is_err(), "nothing happens while the request is open");

    session.interrupt().await.expect("interrupt");
    events.extend(until_turn_end(&mut rx).await);
    assert_eq!(outcome_of(&events), Some(Outcome::Interrupted));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn a_sudden_end_is_reported_and_the_session_loads_again() {
    let setup = setup();
    let mut first = steps(&setup.records, "start", "permission");
    first.push(Step::Close);
    let mut second: Vec<Step> = steps(&setup.records, "start", "normal")[..2].to_vec();
    second.extend(steps(&setup.records, "load", "after_load"));
    second.extend(steps(&setup.records, "after_load", "end"));
    let (adapter, spawner) = adapter(vec![first, second], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    // The end can come before the turn's end event, because the reader sees the close first.
    let mut seen = until_turn_end(&mut rx).await;
    while !seen.iter().any(|body| matches!(body, EventBody::Exit { .. })) {
        seen.push(next(&mut rx).await);
    }
    session.send("hello", SendMode::default()).await.expect("send after the end");
    let events = until_turn_end(&mut rx).await;
    assert!(
        events
            .iter()
            .any(|body| matches!(body, EventBody::Started { native_session_id: Some(_), .. })),
        "{events:?}"
    );
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
    assert_eq!(spawner.scripts_left(), 0, "a second process was started");
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn opening_with_a_resume_id_loads_the_recorded_session() {
    let setup = setup();
    let id = recorded_session_id(&setup.records);
    let mut script: Vec<Step> = steps(&setup.records, "start", "normal")[..2].to_vec();
    script.extend(steps(&setup.records, "load", "after_load"));
    script.extend(steps(&setup.records, "after_load", "end"));
    let (adapter, spawner) = adapter(vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let mut resumed = spec(&setup.root, no_network());
    resumed.resume = Some(id.clone());
    let session = adapter.open(resumed, tx).await.expect("open");
    // The history that the agent replays is not forwarded: the job already has it. Only the
    // started event comes.
    let mut replayed = Vec::new();
    let started = loop {
        match next(&mut rx).await {
            EventBody::Started { native_session_id, .. } => break native_session_id,
            other => replayed.push(other),
        }
    };
    assert_eq!(started.as_deref(), Some(id.as_str()));
    assert!(replayed.is_empty(), "the replayed history was forwarded again: {replayed:?}");
    session.send("hello", SendMode::default()).await.expect("send");
    assert_eq!(outcome_of(&until_turn_end(&mut rx).await), Some(Outcome::Done));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn a_missing_program_is_not_installed_when_the_session_opens() {
    /// A spawner that cannot find the program, as the supervisor's does for a missing binary.
    struct MissingProgram;

    #[async_trait::async_trait]
    impl Spawner for MissingProgram {
        async fn spawn(&self, _: ProcessSpec) -> Result<ChildIo, AgentError> {
            Err(AgentError::Io(std::io::Error::from(std::io::ErrorKind::NotFound)))
        }
    }

    let setup = setup();
    let missing = PathBuf::from("/definitely/not/installed/opencode");
    let adapter = AcpAdapter::new(Launch::opencode(missing, Vec::new()), Arc::new(MissingProgram));
    let (tx, _rx) = mpsc::channel(8);
    let error = adapter.open(spec(&setup.root, allow_everything()), tx).await.err();
    assert!(matches!(error, Some(AgentError::NotInstalled(_))), "{error:?}");
}

#[tokio::test]
async fn a_fork_is_refused_instead_of_changing_the_original_session() {
    let setup = setup();
    let id = recorded_session_id(&setup.records);
    let script = steps(&setup.records, "start", "normal");
    let (adapter, _spawner) = adapter(vec![script], None);
    let (tx, _rx) = mpsc::channel(8);
    let mut forked = spec(&setup.root, no_network());
    forked.resume = Some(id);
    forked.resume_as = ResumeAs::Fork;
    let error = adapter.open(forked, tx).await.err();
    assert!(matches!(error, Some(AgentError::Unsupported(_))), "{error:?}");
}

#[tokio::test]
async fn instructions_are_said_to_be_ignored_over_acp() {
    let setup = setup();
    let script = steps(&setup.records, "start", "normal");
    let (adapter, _spawner) = adapter(vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let mut with_instructions = spec(&setup.root, no_network());
    with_instructions.instructions = Some("Answer in French.".into());
    let _session = adapter.open(with_instructions, tx).await.expect("open");
    let notices = loop {
        match next(&mut rx).await {
            EventBody::Notice { text, .. } if text.contains("instructions") => break text,
            EventBody::Started { .. } => panic!("no notice that the instructions are ignored"),
            _ => {}
        }
    };
    assert!(notices.contains("ignored"), "{notices}");
}

#[tokio::test]
async fn garbage_and_unknown_messages_become_notices() {
    let setup = setup();
    let session_id = session_of(&setup);
    let extra = vec![
        Step::Raw("this is not json".into()),
        Step::Raw("[1, 2, 3]".into()),
        Step::Emit(json!({ "jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": session_id, "update": { "sessionUpdate": "mystery_kind" } } })),
        Step::Emit(
            json!({ "jsonrpc": "2.0", "id": 90, "method": "some/unknown", "params": { "sessionId": session_id } }),
        ),
        Step::Expect {
            msg: json!({ "jsonrpc": "2.0", "id": 90, "error": { "code": -32601, "message": "method not supported" } }),
            strict: false,
        },
    ];
    let (adapter, spawner) = adapter(vec![with_steps_after_prompt(&setup.records, extra)], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    let warnings: Vec<String> = events
        .iter()
        .filter_map(|body| match body {
            EventBody::Notice { level: Level::Warning, text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(warnings.iter().any(|text| text.contains("unreadable")), "{warnings:?}");
    assert!(warnings.iter().any(|text| text.contains("mystery_kind")), "{warnings:?}");
    assert!(warnings.iter().any(|text| text.contains("some/unknown")), "{warnings:?}");
    assert_script_kept(&spawner);
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
}

fn read_request(id: u64, session: &str, path: &str) -> Step {
    Step::Emit(json!({ "jsonrpc": "2.0", "id": id, "method": "fs/read_text_file",
        "params": { "sessionId": session, "path": path } }))
}

#[tokio::test]
async fn files_are_read_inside_the_folder_only() {
    let setup = setup();
    let session_id = session_of(&setup);
    std::fs::write(setup.root.join("notes.txt"), "one\ntwo\n").expect("write");
    let inside = setup.root.join("notes.txt").to_string_lossy().into_owned();
    let outside =
        std::env::temp_dir().join("outside-the-folder.txt").to_string_lossy().into_owned();
    let extra = vec![
        read_request(91, &session_id, &inside),
        Step::Expect {
            msg: json!({ "jsonrpc": "2.0", "id": 91, "result": { "content": "one\ntwo" } }),
            strict: true,
        },
        read_request(92, &session_id, &outside),
        Step::Expect {
            msg: json!({ "jsonrpc": "2.0", "id": 92, "error": { "code": -32602, "message": "x" } }),
            strict: false,
        },
    ];
    let (adapter, spawner) = adapter(vec![with_steps_after_prompt(&setup.records, extra)], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    // A read inside the folder goes to the engine, which allows it here; the file outside is refused
    // without any request.
    let (mut events, request) = until_request(&mut rx).await;
    session.answer(&request.id, allow_once()).await.expect("the engine answers");
    events.extend(until_turn_end(&mut rx).await);
    assert_script_kept(&spawner);
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
}

/// A read inside the folder that the engine refuses gives the agent no content.
#[tokio::test]
async fn a_read_inside_the_folder_that_the_engine_denies_gives_no_content() {
    let setup = setup();
    let session_id = session_of(&setup);
    std::fs::write(setup.root.join(".env"), "KEY=secret\n").expect("write");
    let inside = setup.root.join(".env").to_string_lossy().into_owned();
    let extra = vec![
        read_request(94, &session_id, &inside),
        Step::Expect {
            msg: json!({ "jsonrpc": "2.0", "id": 94, "error": { "code": -32602, "message": "x" } }),
            strict: false,
        },
    ];
    let (adapter, spawner) = adapter(vec![with_steps_after_prompt(&setup.records, extra)], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    let (mut events, request) = until_request(&mut rx).await;
    let deny = Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None };
    session.answer(&request.id, deny).await.expect("the engine refuses");
    events.extend(until_turn_end(&mut rx).await);
    assert_script_kept(&spawner);
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
}

#[tokio::test]
async fn a_read_the_policy_asks_about_waits_for_the_user() {
    let setup = setup();
    let session_id = session_of(&setup);
    std::fs::write(setup.root.join("notes.txt"), "secret\n").expect("write");
    let inside = setup.root.join("notes.txt").to_string_lossy().into_owned();
    let extra = vec![
        read_request(93, &session_id, &inside),
        Step::Expect {
            msg: json!({ "jsonrpc": "2.0", "id": 93, "result": { "content": "secret" } }),
            strict: true,
        },
    ];
    let (adapter, spawner) = adapter(vec![with_steps_after_prompt(&setup.records, extra)], None);
    let policy = Policy {
        rules: vec![PolicyRule {
            action: Action::Read,
            pattern: "*.txt".into(),
            effect: Effect::Ask,
        }],
        ..no_network()
    };
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, policy), tx).await.expect("open");
    let _ = next(&mut rx).await;
    session.send("hello", SendMode::default()).await.expect("send");
    let (mut events, request) = until_request(&mut rx).await;
    assert_eq!(request.action, Some(Action::Read));
    session.answer(&request.id, allow_once()).await.expect("answer");
    events.extend(until_turn_end(&mut rx).await);
    assert_script_kept(&spawner);
    assert_eq!(outcome_of(&events), Some(Outcome::Done));
}

#[tokio::test]
async fn a_turn_ends_with_its_whole_reply_as_one_message() {
    let setup = setup();
    let (adapter, _spawner) = adapter(vec![steps(&setup.records, "start", "permission")], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("hello", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    let streamed: String = events
        .iter()
        .filter_map(|body| match body {
            EventBody::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    let messages: Vec<(usize, &String)> = events
        .iter()
        .enumerate()
        .filter_map(|(at, body)| match body {
            EventBody::Message { text } => Some((at, text)),
            _ => None,
        })
        .collect();
    assert!(streamed.contains("Hello"), "text was {streamed:?}");
    assert_eq!(messages.len(), 1, "{events:?}");
    assert_eq!(messages[0].1, &streamed);
    let last_text = events.iter().rposition(|body| matches!(body, EventBody::Text { .. }));
    let end = events.len() - 1;
    assert!(last_text.is_some_and(|at| at < messages[0].0) && messages[0].0 < end, "{events:?}");
}

#[tokio::test]
async fn the_usage_of_a_prompt_answer_is_sent_as_the_session_total() {
    let setup = setup();
    let (adapter, _spawner) = adapter(vec![with_prompt_usage(&setup.records, 12, 5)], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("hello", SendMode::default()).await.expect("send");
    let events = until_turn_end(&mut rx).await;
    let totals: Vec<&Tokens> = events
        .iter()
        .filter_map(|body| match body {
            EventBody::Tokens(tokens) => Some(tokens),
            _ => None,
        })
        .collect();
    assert_eq!(totals.len(), 1, "{events:?}");
    assert_eq!((totals[0].input, totals[0].output), (12, 5));
    assert_eq!(totals[0].cache_read + totals[0].cache_write, 0);
    assert!(totals[0].cost_usd.is_none());
}

#[tokio::test]
async fn antigravity_is_refused_when_nothing_asks_and_the_policy_does_not_allow_everything() {
    let setup = setup();
    let (adapter, spawner) = antigravity(false, vec![steps(&setup.records, "start", "permission")]);
    let (tx, _rx) = mpsc::channel(4);
    let error = adapter.open(spec(&setup.root, no_network()), tx).await.err();
    let refused = matches!(
        error,
        Some(AgentError::Unsupported(why)) if why.contains("full access") && why.contains("Antigravity")
    );
    assert!(refused, "the job must be refused with the reason: {error:?}");
    assert_eq!(spawner.scripts_left(), 1, "no process may start for a refused job");
}

#[tokio::test]
async fn antigravity_starts_when_its_policy_allows_everything() {
    let setup = setup();
    let (adapter, spawner) = antigravity(false, vec![steps(&setup.records, "start", "permission")]);
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));
    assert_eq!(spawner.scripts_left(), 0);
}

#[tokio::test]
async fn a_policy_that_leaves_one_action_to_rules_is_refused() {
    let setup = setup();
    let (adapter, _spawner) =
        antigravity(false, vec![steps(&setup.records, "start", "permission")]);
    let (tx, _rx) = mpsc::channel(4);
    let mut policy = allow_everything();
    policy.rules.retain(|rule| rule.action != Action::Network);
    let refused = adapter.open(spec(&setup.root, policy), tx).await.err();
    assert!(matches!(refused, Some(AgentError::Unsupported(_))), "{refused:?}");
}

#[tokio::test]
async fn a_denied_read_or_tool_refuses_antigravity_too() {
    let setup = setup();
    let (adapter, spawner) = antigravity(false, vec![steps(&setup.records, "start", "permission")]);
    let (tx, _rx) = mpsc::channel(4);
    let mut policy = allow_everything();
    policy.rules.push(PolicyRule {
        action: Action::Read,
        pattern: "*".into(),
        effect: Effect::Deny,
    });
    let refused = adapter.open(spec(&setup.root, policy), tx).await.err();
    assert!(matches!(refused, Some(AgentError::Unsupported(_))), "{refused:?}");
    assert_eq!(spawner.scripts_left(), 1);
}

#[tokio::test]
async fn antigravity_does_not_claim_permission_requests_while_it_does_not_ask() {
    let setup = setup();
    let (adapter, _spawner) =
        antigravity(false, vec![steps(&setup.records, "start", "permission")]);
    let info = adapter.probe().await.expect("probe");
    assert!(info.problem.is_none(), "{:?}", info.problem);
    assert!(!info.abilities.permission_requests);
}

#[tokio::test]
async fn a_line_too_long_to_read_ends_the_agent_and_the_exit_ends_the_turn() {
    let setup = setup();
    let too_long = "x".repeat(16 * 1024 * 1024 + 1);
    let script = with_steps_after_prompt(&setup.records, vec![Step::Raw(too_long)]);
    let (adapter, _spawner) = adapter(vec![script], None);
    let (tx, mut rx) = mpsc::channel(64);
    let session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));

    session.send("hello", SendMode::default()).await.expect("send");
    let mut events = Vec::new();
    loop {
        let body = next(&mut rx).await;
        let exited = matches!(body, EventBody::Exit { .. });
        events.push(body);
        if exited {
            break;
        }
    }
    // Nothing may follow the exit either: a turn end sent after it would reach the next session.
    while let Ok(Some(body)) = tokio::time::timeout(Duration::from_millis(300), rx.recv())
        .await
        .map(|event| event.map(|event| event.body))
    {
        events.push(body);
    }
    assert!(!events.iter().any(|body| matches!(body, EventBody::TurnEnd(_))), "{events:?}");
}

#[tokio::test]
async fn antigravity_sets_the_ask_mode_when_it_is_known_to_ask() {
    let setup = setup();
    let script = with_modes(&setup.records, &["auto", "default"], Some("default"));
    let (adapter, spawner) = antigravity(true, vec![script]);
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));
    assert_eq!(spawner.scripts_left(), 0);
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn an_ask_mode_the_session_does_not_offer_refuses_the_job() {
    let setup = setup();
    let script = with_modes(&setup.records, &["auto"], None);
    let (adapter, _spawner) = antigravity(true, vec![script]);
    let (tx, _rx) = mpsc::channel(4);
    let error = adapter.open(spec(&setup.root, no_network()), tx).await.err();
    assert!(matches!(error, Some(AgentError::Unsupported(why)) if why.contains("does not offer")));
}

#[tokio::test]
async fn an_ask_mode_the_answer_does_not_confirm_refuses_the_job() {
    let setup = setup();
    let script = with_modes(&setup.records, &["auto", "default"], Some("auto"));
    let (adapter, spawner) = antigravity(true, vec![script]);
    let (tx, _rx) = mpsc::channel(4);
    let error = adapter.open(spec(&setup.root, no_network()), tx).await.err();
    assert!(matches!(error, Some(AgentError::Unsupported(why)) if why.contains("did not confirm")));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn no_mode_is_set_while_the_program_is_not_known_to_ask() {
    let setup = setup();
    let script = with_modes(&setup.records, &["auto", "default"], None);
    let (adapter, spawner) = antigravity(false, vec![script]);
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, allow_everything()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));
    assert_script_kept(&spawner);
}

#[tokio::test]
async fn antigravity_starts_without_full_access_once_it_is_known_to_ask() {
    let setup = setup();
    let script = with_modes(&setup.records, &["auto", "default"], Some("default"));
    let (adapter, spawner) = antigravity(true, vec![script]);
    let (tx, mut rx) = mpsc::channel(64);
    let _session = adapter.open(spec(&setup.root, no_network()), tx).await.expect("open");
    assert!(matches!(next(&mut rx).await, EventBody::Started { .. }));
    assert_eq!(spawner.scripts_left(), 0);
}

#[tokio::test]
async fn an_output_schema_is_refused_before_anything_starts() {
    let setup = setup();
    let (adapter, spawner) = adapter(Vec::new(), None);
    let (tx, _rx) = mpsc::channel(4);
    let mut with_schema = spec(&setup.root, no_network());
    with_schema.output_schema = Some(json!({ "type": "object" }));
    let refused = adapter.open(with_schema, tx).await;
    assert!(matches!(refused, Err(AgentError::Unsupported(_))));
    assert_eq!(spawner.scripts_left(), 0);
}

#[tokio::test]
async fn a_missing_program_is_reported_as_not_installed() {
    let spawner = FakeSpawner::new(Vec::new(), None);
    let missing = PathBuf::from("/definitely/not/installed/opencode");
    let adapter = AcpAdapter::new(Launch::opencode(missing, Vec::new()), spawner);
    let info = adapter.probe().await.expect("probe");
    assert!(info.program.is_none());
    assert!(info.problem.as_deref().is_some_and(|text| text.contains("not installed")));
}

#[tokio::test]
async fn antigravity_usage_comes_from_agy_usage() {
    let usage = include_str!("fixtures/agy/usage.tsv").to_string();
    let spawner = FakeSpawner::new(Vec::new(), Some(usage));
    let program = std::env::current_exe().expect("the test binary");
    let adapter = AcpAdapter::new(Launch::antigravity(program, Vec::new()), spawner);
    let report = adapter.usage().await.expect("usage");
    assert_eq!(report.source, "agy usage");
    assert_eq!(report.windows.len(), 4);
    assert!(report.windows.iter().all(|window| window.model.is_none()), "no models are known yet");
    assert_eq!(report.windows[0].percent_left, 74.0);
    assert!(report.note.is_none());
}

#[tokio::test]
async fn opencode_usage_is_unknown() {
    let setup = setup();
    let (adapter, _spawner) = adapter(Vec::new(), None);
    let report = adapter.usage().await.expect("usage");
    assert!(report.windows.is_empty());
    assert!(report.note.as_deref().is_some_and(|note| note.starts_with("unknown")));
    drop(setup);
}

#[tokio::test]
async fn a_restricted_opencode_job_is_refused_before_it_starts() {
    let setup = setup();
    let spawner = FakeSpawner::new(vec![steps(&setup.records, "start", "permission")], None);
    let program = std::env::current_exe().expect("the test binary");
    let adapter = AcpAdapter::new(Launch::opencode(program, Vec::new()), spawner.clone());
    let (tx, _rx) = mpsc::channel(64);
    let error = adapter.open(spec(&setup.root, no_network()), tx).await.err();
    let refused = matches!(
        error,
        Some(AgentError::Unsupported(why)) if why.contains("OpenCode")
    );
    assert!(refused, "the job must be refused with the reason: {error:?}");
    assert_eq!(spawner.scripts_left(), 1, "no process may start for a refused job");
}

fn session_of(setup: &Setup) -> String {
    recorded_session_id(&setup.records)
}
