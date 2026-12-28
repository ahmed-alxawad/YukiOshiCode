//! The adapter against a fake `codex app-server` that replays the recorded sessions in `fixtures/`,
//! and against broken servers: garbage output, a sudden end, and answers that never come.

mod support;

use std::{path::PathBuf, sync::Arc, time::Duration};

use serde_json::{Value, json};
use support::{FakeSpawner, Step, client_requests, fixture, lock, raw_line, script_from_fixture};
use tokio::sync::mpsc;
use yukioshi_agent_codex::CodexAdapter;
use yukioshi_agent_protocol::{
    Access, Action, Adapter, AdapterEvent, AgentError, Answer, Decision, Effect, EventBody, Level,
    Outcome, Policy, PolicyRule, ResumeAs, Scope, SendMode, Session, SessionSpec, Tokens,
    ToolStatus,
};

const RPC_TIMEOUT: Duration = Duration::from_secs(2);
const EVENT_PATIENCE: Duration = Duration::from_secs(10);
/// The thread that the project recording of 26 December created. Its id is not personal data.
/// The thread of the read-only recording of 26 December, for the sessions that ask for read-only access.
const RECORDED_READ_ONLY_THREAD: &str = "01a2b19e-9e9a-7f81-bf53-9042667d7d9b";
const RECORDED_THREAD: &str = "01a2b19e-c086-7fb0-9e8e-024cfcd06ce4";

/// A recorded session whose `thread/start` answer is the one a real Codex 0.180.0 gave for the
/// settings that these tests ask for (`fixtures/app-server-0.180.0-2026-12-26-project.jsonl`,
/// recorded with no turn started). That answer replaces the old one, and the old thread id that the
/// turns name is changed to the new one, so that events still reach their thread. Nothing else of
/// the recording changes. The old recordings had no thread-level settings, so Codex reported them
/// as looser than asked; the new answer is what the check must accept.
fn started_fixture(name: &str) -> String {
    started_from(name, "app-server-0.180.0-2026-12-26-project")
}

/// The same for the sessions that ask for read-only access. The old resume recording reports a
/// read-only thread, and its resume request sent no sandbox settings, so Codex answered with its
/// own default. A read-only session sends the same read-only settings, so this is the session
/// those old resume answers describe.
fn read_only_fixture(name: &str) -> String {
    started_from(name, "app-server-0.180.0-2026-12-26-read-only")
}

fn started_from(name: &str, recording: &str) -> String {
    let recorded = fixture(recording);
    let answer = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a recorded line"))
        .find(|entry| entry["dir"] == "out" && entry["msg"]["result"]["thread"].is_object())
        .expect("the recorded thread answer");
    let new_thread =
        answer["msg"]["result"]["thread"]["id"].as_str().unwrap_or_default().to_owned();
    let old = fixture(name);
    let entries: Vec<Value> =
        old.lines().map(|line| serde_json::from_str(line).expect("a fixture line")).collect();
    // The answer to thread/start is replaced. A recording that resumes a thread has no such request
    // and keeps its own answer; only its thread id changes.
    let start_id = entries
        .iter()
        .find(|entry| entry["dir"] == "in" && entry["msg"]["method"] == "thread/start")
        .map(|entry| entry["msg"]["id"].clone());
    let old_thread = entries
        .iter()
        .find(|entry| entry["dir"] == "out" && entry["msg"]["result"]["thread"].is_object())
        .and_then(|entry| entry["msg"]["result"]["thread"]["id"].as_str())
        .map(str::to_owned);
    let text = entries
        .iter()
        .map(|entry| {
            let is_start_answer = start_id.as_ref().is_some_and(|id| {
                entry["dir"] == "out"
                    && entry["msg"]["id"] == *id
                    && entry["msg"]["result"].is_object()
            });
            if is_start_answer {
                let mut replaced = answer.clone();
                replaced["msg"]["id"] = entry["msg"]["id"].clone();
                replaced.to_string()
            } else {
                entry.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    // The thread id that the turns and events name becomes the id of the recorded thread. Only this
    // identifier changes; routing by thread id needs the two to agree.
    match old_thread {
        Some(old) => text.replace(&old, &new_thread),
        None => text,
    }
}

fn adapter(spawner: &Arc<FakeSpawner>) -> CodexAdapter {
    CodexAdapter::with_rpc_timeout(spawner.clone(), PathBuf::from("/fake/codex"), RPC_TIMEOUT)
}

fn spec(policy: Policy) -> SessionSpec {
    SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: PathBuf::from("/work/session"),
        model: None,
        effort: None,
        policy,
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    }
}

fn ask_everything() -> Policy {
    Policy {
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Off,
        rules: Vec::new(),
    }
}

fn read_only() -> Policy {
    Policy {
        access: Access::ReadOnly,
        network: yukioshi_agent_protocol::Network::Off,
        rules: Vec::new(),
    }
}

/// Waits for the first event that `pick` accepts. Other events are skipped, and listed if none matches.
async fn expect<T>(
    rx: &mut mpsc::Receiver<AdapterEvent>,
    mut pick: impl FnMut(&EventBody) -> Option<T>,
) -> T {
    let mut skipped = Vec::new();
    loop {
        let event = tokio::time::timeout(EVENT_PATIENCE, rx.recv()).await;
        let Ok(Some(event)) = event else {
            panic!("no matching event within {EVENT_PATIENCE:?}; events seen: {skipped:#?}");
        };
        if let Some(value) = pick(&event.body) {
            return value;
        }
        skipped.push(event.body);
    }
}

fn message(body: &EventBody) -> Option<String> {
    match body {
        EventBody::Message { text } => Some(text.clone()),
        _ => None,
    }
}

fn turn_end(body: &EventBody) -> Option<Outcome> {
    match body {
        EventBody::TurnEnd(end) => Some(end.outcome),
        _ => None,
    }
}

fn running_tool(body: &EventBody) -> Option<()> {
    match body {
        EventBody::Tool(tool) if tool.status == ToolStatus::Running => Some(()),
        _ => None,
    }
}

fn request(body: &EventBody) -> Option<yukioshi_agent_protocol::Request> {
    match body {
        EventBody::Request(request) => Some(request.clone()),
        _ => None,
    }
}

fn notice_with(text: &'static str) -> impl Fn(&EventBody) -> Option<Level> {
    move |body| match body {
        EventBody::Notice { level, text: found } if found.contains(text) => Some(*level),
        _ => None,
    }
}

fn allow_once() -> Answer {
    Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None }
}

fn deny_once() -> Answer {
    Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None }
}

fn assert_no_problems(spawner: &FakeSpawner) {
    let problems = lock(&spawner.log.problems).clone();
    assert!(problems.is_empty(), "the client broke the protocol: {problems:?}");
}

async fn open(
    adapter: &CodexAdapter,
    policy: Policy,
) -> (Box<dyn Session>, mpsc::Receiver<AdapterEvent>) {
    let (tx, rx) = mpsc::channel(256);
    let session =
        adapter.open(spec(policy), tx).await.unwrap_or_else(|error| panic!("open failed: {error}"));
    (session, rx)
}

#[tokio::test]
async fn a_normal_turn_streams_its_message_and_ends_done() {
    let spawner = FakeSpawner::new(vec![script_from_fixture(&started_fixture("turn-normal"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    expect(&mut rx, |b| matches!(b, EventBody::Started { .. }).then_some(())).await;
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, message).await, "kestrel");
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);

    let turns = client_requests(&spawner.log, "turn/start");
    assert_eq!(turns.len(), 1);
    let params = &turns[0]["params"];
    assert_eq!(params["approvalPolicy"], json!("untrusted"));
    assert_eq!(params["sandboxPolicy"]["type"], json!("workspaceWrite"));
    assert_eq!(params["sandboxPolicy"]["excludeSlashTmp"], json!(true));
    // The task text is in the turn sent over stdin, and in no process argument.
    assert!(turns[0].to_string().contains("kestrel"));
    let no_argument_has_the_text = {
        let spawns = spawner.log.spawns.lock().expect("spawns");
        spawns
            .iter()
            .flat_map(|spawn| &spawn.args)
            .all(|arg| !arg.to_string_lossy().contains("kestrel"))
    };
    assert!(no_argument_has_the_text);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_command_permission_can_be_refused_and_the_turn_goes_on() {
    let spawner = FakeSpawner::new(vec![script_from_fixture(&started_fixture("approval-decline"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Run the shell command: touch declined.txt", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let asked = expect(&mut rx, request).await;
    assert_eq!(asked.action, Some(Action::Command));
    assert_eq!(asked.target.as_deref(), Some("touch declined.txt"));
    session.answer(&asked.id, deny_once()).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_command_permission_can_be_allowed() {
    let spawner = FakeSpawner::new(vec![script_from_fixture(&started_fixture("approval-accept"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Run the shell command: touch accepted.txt", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let asked = expect(&mut rx, request).await;
    session.answer(&asked.id, allow_once()).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_file_change_names_its_file_from_the_item_that_started_it() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&started_fixture("file-change-approval"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Use apply_patch to create note.txt containing one word: pong", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let asked = expect(&mut rx, request).await;
    assert_eq!(asked.action, Some(Action::Edit));
    assert_eq!(asked.target.as_deref(), Some("/work/session/note.txt"));
    session.answer(&asked.id, allow_once()).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

/// Even an allow rule of the opening policy does not answer a request in the adapter: the request
/// goes to the engine, which answers it (here, the test plays the engine).
#[tokio::test]
async fn a_policy_allow_is_asked_of_the_engine_and_answered_by_it() {
    let rules = vec![PolicyRule {
        action: Action::Command,
        pattern: "touch *".into(),
        effect: Effect::Allow,
    }];
    let spawner = FakeSpawner::new(vec![script_from_fixture(&started_fixture("approval-accept"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(
        &adapter,
        Policy { access: Access::Project, network: yukioshi_agent_protocol::Network::Off, rules },
    )
    .await;
    session
        .send("Run the shell command: touch accepted.txt", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let asked = expect(&mut rx, request).await;
    assert_eq!(asked.target.as_deref(), Some("touch accepted.txt"));
    session.answer(&asked.id, allow_once()).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_request_the_user_is_not_asked_is_declined_with_an_answer_that_grants_nothing() {
    // Codex asks for a permission and for an elicitation, which YukiOshi Code does not put to the
    // user yet. Each is declined with the answer the protocol gives for that refusal.
    let mut steps = script_from_fixture(&started_fixture("turn-normal"));
    let thread = steps
        .iter()
        .find_map(|step| match step {
            Step::Notify(msg) => msg["params"]["threadId"].as_str().map(str::to_owned),
            _ => None,
        })
        .expect("a thread id in the recording");
    let at = steps
        .iter()
        .position(|step| matches!(step, Step::Expect(m) if m == "turn/start"))
        .unwrap_or(0)
        + 1;
    let asks = [
        (
            json!({"method": "item/permissions/requestApproval", "id": 77, "params": {
                "threadId": thread, "turnId": "turn-1", "itemId": "perm-1",
                "environmentId": "local", "cwd": "/work/session",
                "permissions": {"network": {"enabled": true}}}}),
            json!({"permissions": {}}),
        ),
        (
            json!({"method": "mcpServer/elicitation/request", "id": 78, "params": {
                "threadId": thread, "turnId": "turn-1", "serverName": "docs", "mode": "form"}}),
            json!({"action": "decline", "content": null}),
        ),
    ];
    for (offset, (ask, answer)) in asks.into_iter().enumerate() {
        steps.insert(at + 2 * offset, Step::Ask(ask));
        steps.insert(at + 2 * offset + 1, Step::ExpectAnswer(answer));
    }
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        expect(&mut rx, notice_with("item/permissions/requestApproval")).await,
        Level::Warning
    );
    assert_eq!(expect(&mut rx, notice_with("mcpServer/elicitation/request")).await, Level::Warning);
    assert_eq!(expect(&mut rx, message).await, "kestrel");
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_message_steers_the_running_turn() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&started_fixture("steer-running-turn"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Run the shell command: sleep 20, then reply with the word done.", SendMode::Steer)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    expect(&mut rx, running_tool).await;
    session
        .send("Also end your reply with the word banana.", SendMode::Steer)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, message).await, "done banana");
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_eq!(
        client_requests(&spawner.log, "turn/start").len(),
        1,
        "the steer must not start a turn"
    );
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn an_interrupt_ends_a_running_command() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&started_fixture("interrupt-running-turn"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Run the shell command: sleep 60", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    expect(&mut rx, running_tool).await;
    session.interrupt().await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Interrupted);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn an_interrupt_closes_a_permission_nobody_answered() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&started_fixture("interrupt-pending-approval"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Run the shell command: touch pending.txt", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    expect(&mut rx, request).await;
    session.interrupt().await.unwrap_or_else(|e| panic!("{e}"));
    expect(&mut rx, |b| match b {
        EventBody::RequestClosed { answer: None, .. } => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Interrupted);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_structured_answer_is_sent_with_the_turn_and_comes_back_as_text() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&started_fixture("structured-output"))]);
    let adapter = adapter(&spawner);
    let (tx, mut rx) = mpsc::channel(256);
    let schema = json!({"type": "object", "properties": {"answer": {"type": "string"}}, "required": ["answer"], "additionalProperties": false});
    let mut with_schema = spec(ask_everything());
    with_schema.output_schema = Some(schema.clone());
    let session = adapter.open(with_schema, tx).await.unwrap_or_else(|e| panic!("{e}"));
    session
        .send("Answer with the word ok.", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, message).await, r#"{"answer":"ok"}"#);
    let end = expect(&mut rx, |body| match body {
        EventBody::TurnEnd(end) => Some(end.clone()),
        _ => None,
    })
    .await;
    assert_eq!(end.outcome, Outcome::Done);
    assert_eq!(end.structured, Some(json!({"answer": "ok"})));
    assert_eq!(client_requests(&spawner.log, "turn/start")[0]["params"]["outputSchema"], schema);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn the_rate_limit_reading_is_the_share_left() {
    let spawner = FakeSpawner::new(vec![script_from_fixture(&started_fixture("rate-limits"))]);
    let adapter = adapter(&spawner);
    let report = adapter.usage().await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.windows.len(), 1);
    assert_eq!(report.windows[0].percent_left, 99.0);
    assert_eq!(report.windows[0].resets_at, Some(1_800_548_344_000));
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_missing_program_is_not_installed_when_the_session_opens() {
    // No process can be started: the spawner reports the program as not found.
    let spawner = FakeSpawner::new(Vec::new());
    let adapter = adapter(&spawner);
    let (tx, _rx) = mpsc::channel(8);
    let error = adapter.open(spec(ask_everything()), tx).await.err();
    assert!(matches!(error, Some(AgentError::NotInstalled(_))), "{error:?}");
}

#[tokio::test]
async fn a_fork_is_refused_instead_of_changing_the_original_thread() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&read_only_fixture("resume-after-restart"))]);
    let adapter = adapter(&spawner);
    let (tx, _rx) = mpsc::channel(8);
    let mut forked = spec(read_only());
    forked.resume = Some(RECORDED_READ_ONLY_THREAD.into());
    forked.resume_as = ResumeAs::Fork;
    let error = adapter.open(forked, tx).await.err();
    assert!(matches!(error, Some(AgentError::Unsupported(_))), "{error:?}");
    assert!(client_requests(&spawner.log, "thread/resume").is_empty());
}

#[tokio::test]
async fn a_session_is_resumed_by_its_id_after_a_restart() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&read_only_fixture("resume-after-restart"))]);
    let adapter = adapter(&spawner);
    let (tx, mut rx) = mpsc::channel(256);
    let mut resumed = spec(read_only());
    resumed.resume = Some(RECORDED_READ_ONLY_THREAD.into());
    let session = adapter.open(resumed, tx).await.unwrap_or_else(|e| panic!("{e}"));
    session
        .send("What single word did you reply to my first message? One word only.", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, message).await, "kestrel");
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_eq!(client_requests(&spawner.log, "thread/resume").len(), 1);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_resumed_session_counts_only_the_calls_it_made_after_the_resume() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&read_only_fixture("resume-after-restart"))]);
    let adapter = adapter(&spawner);
    let (tx, mut rx) = mpsc::channel(256);
    let mut resumed = spec(read_only());
    resumed.resume = Some(RECORDED_READ_ONLY_THREAD.into());
    let session = adapter.open(resumed, tx).await.unwrap_or_else(|e| panic!("{e}"));
    session
        .send("What single word did you reply to my first message? One word only.", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let (totals, messages) = tokens_and_messages_until_turn_end(&mut rx).await;
    assert_eq!(messages, ["kestrel"]);
    // The repeated usage of the old turn comes before the first turn and is not counted. The one
    // model call of this session is.
    assert_eq!(totals.len(), 1);
    assert_eq!(
        totals.last().copied().unwrap_or_default(),
        Tokens { input: 4462, output: 7, cache_read: 24185, cache_write: 0, cost_usd: None }
    );
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

/// Every usage report and message up to the end of the turn, in the order they came.
async fn tokens_and_messages_until_turn_end(
    rx: &mut mpsc::Receiver<AdapterEvent>,
) -> (Vec<Tokens>, Vec<String>) {
    let (mut totals, mut messages) = (Vec::new(), Vec::new());
    loop {
        let body = expect(rx, |body| Some(body.clone())).await;
        if turn_end(&body).is_some() {
            return (totals, messages);
        }
        match (&body, message(&body)) {
            (EventBody::Tokens(tokens), _) => totals.push(*tokens),
            (_, Some(text)) => messages.push(text),
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_turn_of_several_model_calls_reports_the_sum_of_its_calls() {
    let spawner =
        FakeSpawner::new(vec![script_from_fixture(&started_fixture("steer-running-turn"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Run the shell command: sleep 20, then reply with the word done.", SendMode::Steer)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    expect(&mut rx, running_tool).await;
    session
        .send("Also end your reply with the word banana.", SendMode::Steer)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let (totals, _) = tokens_and_messages_until_turn_end(&mut rx).await;
    // Three model calls. Each report is the running total of the session, so the last one counts
    // every call once.
    assert_eq!(totals.len(), 3);
    assert_eq!(
        totals.last().copied().unwrap_or_default(),
        Tokens { input: 302, output: 87, cache_read: 70675, cache_write: 0, cost_usd: None }
    );
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

/// The approval of the recording, cut off when the server asks: the process then crashes.
fn approval_cut_short_by_a_crash() -> Vec<Step> {
    let mut steps = Vec::new();
    for step in script_from_fixture(&read_only_fixture("approval-decline")) {
        let is_ask = matches!(step, Step::Ask(_));
        steps.push(step);
        if is_ask {
            steps.push(Step::Crash(1));
            break;
        }
    }
    steps
}

#[tokio::test]
async fn an_answer_to_a_request_that_died_with_its_process_is_refused() {
    let spawner = FakeSpawner::new(vec![
        approval_cut_short_by_a_crash(),
        script_from_fixture(&read_only_fixture("resume-after-restart")),
    ]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, read_only()).await;
    session
        .send("Run the shell command: touch declined.txt", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let asked = expect(&mut rx, request).await;
    expect(&mut rx, |b| matches!(b, EventBody::RequestClosed { answer: None, .. }).then_some(()))
        .await;
    expect(&mut rx, |b| match b {
        EventBody::TurnEnd(end) => panic!("the turn was failed: {:?}", end.error),
        EventBody::Exit { .. } => Some(()),
        _ => None,
    })
    .await;
    let late = session.answer(&asked.id, deny_once()).await.err();
    assert!(late.is_some(), "got {late:?}");
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

/// The first turn of the recording, cut off right after the server has accepted it.
fn turn_cut_short_by_a_crash() -> Vec<Step> {
    let mut steps = Vec::new();
    for step in script_from_fixture(&read_only_fixture("turn-normal")) {
        let is_turn_start = matches!(&step, Step::Expect(method) if method == "turn/start");
        steps.push(step);
        if is_turn_start {
            steps.push(Step::Answer(json!({"result": {"turn": {"id": "turn-before-crash", "status": "inProgress", "items": [], "error": null}}})));
            steps.push(Step::Crash(1));
            return steps;
        }
    }
    steps
}

#[tokio::test]
async fn a_sudden_end_mid_turn_ends_the_session_so_the_engine_restarts_it() {
    let spawner = FakeSpawner::new(vec![turn_cut_short_by_a_crash()]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, read_only()).await;
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    // The turn is not failed here: the exit says why, and the engine restarts the job.
    let reason = expect(&mut rx, |b| match b {
        EventBody::TurnEnd(end) => panic!("the turn was failed: {:?}", end.error),
        EventBody::Exit { reason, .. } => Some(reason.clone().unwrap_or_default()),
        _ => None,
    })
    .await;
    assert!(reason.contains("app-server ended"), "{reason}");
    assert_eq!(spawner.log.spawns_count(), 1);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn garbage_output_becomes_a_warning_and_the_turn_goes_on() {
    let mut steps = script_from_fixture(&started_fixture("turn-normal"));
    let at =
        steps.iter().position(|s| matches!(s, Step::Expect(m) if m == "turn/start")).unwrap_or(0)
            + 1;
    steps.insert(at, raw_line("this is not a message"));
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx, notice_with("not a message")).await, Level::Warning);
    assert_eq!(expect(&mut rx, message).await, "kestrel");
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn an_answer_that_never_comes_is_a_timeout_not_a_hang() {
    let spawner = FakeSpawner::new(vec![vec![Step::Expect("initialize".into())]]);
    let adapter = adapter(&spawner);
    let (tx, _rx) = mpsc::channel(8);
    let error = adapter.open(spec(ask_everything()), tx).await.err();
    assert!(matches!(error, Some(AgentError::Timeout(_))), "got {error:?}");
    adapter.shutdown().await;
}

/// The old recording's answer to thread/start, unchanged. It was made without the thread-level
/// settings, so Codex reported no exclusions of the temporary folders. The check must refuse it.
#[tokio::test]
async fn the_old_recorded_answer_without_the_thread_settings_is_refused() {
    let mut steps = script_from_fixture(&fixture("turn-normal"));
    let start = steps
        .iter()
        .position(|step| matches!(step, Step::Expect(method) if method == "thread/start"))
        .expect("the request thread/start");
    let answer = start
        + steps[start..]
            .iter()
            .position(|step| matches!(step, Step::Answer(_)))
            .expect("the answer to thread/start");
    steps.truncate(answer + 1);
    steps.push(Step::Expect("thread/unsubscribe".into()));
    steps.push(Step::Answer(json!({"result": {}})));
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (tx, _rx) = mpsc::channel(8);
    let error = adapter.open(spec(ask_everything()), tx).await.err();
    assert!(
        matches!(&error, Some(AgentError::Protocol(text)) if text.contains("looser")),
        "got {error:?}"
    );
    assert_eq!(client_requests(&spawner.log, "thread/unsubscribe").len(), 1);
    adapter.shutdown().await;
}

/// A spawner whose children run in an outer sandbox, as the supervisor's do: the network `service`
/// is then asked of Codex as on.
struct SandboxedSpawner(Arc<FakeSpawner>);

#[async_trait::async_trait]
impl yukioshi_agent_protocol::Spawner for SandboxedSpawner {
    async fn spawn(
        &self,
        spec: yukioshi_agent_protocol::ProcessSpec,
    ) -> Result<yukioshi_agent_protocol::ChildIo, AgentError> {
        self.0.spawn(spec).await
    }

    fn enforces_sandbox(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn a_read_only_job_with_service_network_is_accepted_when_codex_has_no_network() {
    // Codex answers a read-only thread with its network off, which is tighter than the `service`
    // network asked for, so the session opens. A looser answer is still refused (see policy tests).
    let fake =
        FakeSpawner::new(vec![script_from_fixture(&read_only_fixture("resume-after-restart"))]);
    let adapter = CodexAdapter::with_rpc_timeout(
        Arc::new(SandboxedSpawner(fake.clone())),
        PathBuf::from("/fake/codex"),
        RPC_TIMEOUT,
    );
    let mut resumed = spec(Policy {
        access: Access::ReadOnly,
        network: yukioshi_agent_protocol::Network::Service,
        rules: Vec::new(),
    });
    resumed.resume = Some(RECORDED_READ_ONLY_THREAD.into());
    let (tx, _rx) = mpsc::channel(256);
    adapter.open(resumed, tx).await.unwrap_or_else(|e| panic!("open failed: {e}"));
    assert_no_problems(&fake);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_session_that_codex_reports_as_looser_than_asked_is_refused() {
    let steps = vec![
        Step::Expect("initialize".into()),
        Step::Answer(json!({"result": {"platformOs": "linux"}})),
        Step::Expect("initialized".into()),
        Step::Expect("thread/start".into()),
        Step::Answer(json!({"result": {
            "thread": {"id": "loose-thread"},
            "approvalPolicy": "untrusted",
            "sandbox": {"type": "dangerFullAccess"}
        }})),
    ];
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (tx, _rx) = mpsc::channel(8);
    let error = adapter.open(spec(ask_everything()), tx).await.err();
    assert!(
        matches!(&error, Some(AgentError::Protocol(text)) if text.contains("looser")),
        "got {error:?}"
    );
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_session_that_codex_reports_as_looser_than_asked_lets_go_of_its_thread() {
    let steps = vec![
        Step::Expect("initialize".into()),
        Step::Answer(json!({"result": {"platformOs": "linux"}})),
        Step::Expect("initialized".into()),
        Step::Expect("thread/start".into()),
        Step::Answer(json!({"result": {
            "thread": {"id": "loose-thread"},
            "approvalPolicy": "untrusted",
            "sandbox": {"type": "dangerFullAccess"}
        }})),
        Step::Expect("thread/unsubscribe".into()),
        Step::Answer(json!({"result": {}})),
    ];
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (tx, _rx) = mpsc::channel(8);
    let error = adapter.open(spec(ask_everything()), tx).await.err();
    assert!(
        matches!(&error, Some(AgentError::Protocol(text)) if text.contains("looser")),
        "got {error:?}"
    );
    assert_eq!(client_requests(&spawner.log, "thread/unsubscribe").len(), 1);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_line_too_long_to_read_ends_the_session_with_its_reason() {
    let mut steps = script_from_fixture(&started_fixture("turn-normal"));
    // After the answer to turn/start, so that the turn is open when the line comes.
    let start =
        steps.iter().position(|s| matches!(s, Step::Expect(m) if m == "turn/start")).unwrap_or(0);
    let at =
        start + steps[start..].iter().position(|s| matches!(s, Step::Answer(_))).unwrap_or(0) + 1;
    // One byte more than the limit of a line (16 MiB).
    let mut too_long = vec![b'x'; 16 * 1024 * 1024 + 1];
    too_long.push(b'\n');
    steps.insert(at, Step::Raw(too_long));
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    // The turn is not failed: the exit carries the reason, and the engine restarts the job.
    let reason = expect(&mut rx, |b| match b {
        EventBody::TurnEnd(end) => panic!("the turn was failed: {:?}", end.error),
        EventBody::Exit { reason, .. } => Some(reason.clone().unwrap_or_default()),
        _ => None,
    })
    .await;
    assert!(reason.contains("cannot be read"));
    adapter.shutdown().await;
}

#[tokio::test]
async fn two_sessions_share_one_process_and_each_gets_its_own_events() {
    let first = script_from_fixture(&started_fixture("turn-normal"))
        .into_iter()
        .filter(|s| !matches!(s, Step::Finish(_)))
        .collect::<Vec<_>>();
    // From the thread/start request on. The lines are read back, so that the search does not depend
    // on how they are spaced.
    let second_text = started_fixture("turn-normal")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a fixture line"))
        .skip_while(|entry| !(entry["dir"] == "in" && entry["msg"]["method"] == "thread/start"))
        .map(|entry| entry.to_string().replace(RECORDED_THREAD, "second-thread"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut script = first;
    script.extend(script_from_fixture(&second_text));
    let spawner = FakeSpawner::new(vec![script]);
    let adapter = adapter(&spawner);
    let (a, mut rx_a) = open(&adapter, ask_everything()).await;
    a.send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx_a, turn_end).await, Outcome::Done);
    let (b, mut rx_b) = open(&adapter, ask_everything()).await;
    assert_eq!(b.native_session_id().as_deref(), Some("second-thread"));
    b.send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(expect(&mut rx_b, message).await, "kestrel");
    assert_eq!(expect(&mut rx_b, turn_end).await, Outcome::Done);
    assert!(rx_a.try_recv().map_or(true, |event| !matches!(event.body, EventBody::Message { .. })));
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn shutting_down_ends_the_sessions_with_an_exit() {
    let spawner = FakeSpawner::new(vec![script_from_fixture(&started_fixture("turn-normal"))]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    adapter.shutdown().await;
    let reason = expect(&mut rx, |b| match b {
        EventBody::Exit { reason, .. } => reason.clone(),
        _ => None,
    })
    .await;
    assert!(reason.contains("shut down"));
    assert!(session.send("hello", SendMode::Queue).await.is_err());
}

#[tokio::test]
async fn probe_reports_the_installed_version_and_the_models() {
    let model_list = json!({"result": {"data": [{
        "model": "gpt-6-luna",
        "displayName": "GPT-6-Luna",
        "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "medium"}]
    }], "nextCursor": null}});
    let steps = vec![
        Step::Expect("initialize".into()),
        Step::Answer(json!({"result": {"platformOs": "linux"}})),
        Step::Expect("initialized".into()),
        Step::Expect("model/list".into()),
        Step::Answer(model_list),
    ];
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let info = adapter.probe().await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(info.version.as_deref(), Some("0.179.0"));
    assert_eq!(info.models.len(), 1);
    assert_eq!(info.models[0].id, "gpt-6-luna");
    assert_eq!(info.models[0].efforts, ["low", "medium"]);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}

#[tokio::test]
async fn a_declined_permission_says_what_was_asked_and_what_the_user_can_do() {
    // The notice names the permission Codex asked for, says that it was declined, and says what
    // the user can do: the job's access and network are fixed when it starts.
    let mut steps = script_from_fixture(&started_fixture("turn-normal"));
    let thread = steps
        .iter()
        .find_map(|step| match step {
            Step::Notify(msg) => msg["params"]["threadId"].as_str().map(str::to_owned),
            _ => None,
        })
        .expect("a thread id in the recording");
    let at = steps
        .iter()
        .position(|step| matches!(step, Step::Expect(m) if m == "turn/start"))
        .unwrap_or(0)
        + 1;
    let ask = json!({"method": "item/permissions/requestApproval", "id": 79, "params": {
        "threadId": thread, "turnId": "turn-1", "itemId": "perm-2",
        "environmentId": "local", "cwd": "/work/session",
        "reason": "The build needs the registry.",
        "permissions": {"network": {"enabled": true}}}});
    steps.insert(at, Step::Ask(ask));
    steps.insert(at + 1, Step::ExpectAnswer(json!({"permissions": {}})));
    let spawner = FakeSpawner::new(vec![steps]);
    let adapter = adapter(&spawner);
    let (session, mut rx) = open(&adapter, ask_everything()).await;
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let text = expect(&mut rx, |body| match body {
        EventBody::Notice { text, .. } if text.contains("item/permissions/requestApproval") => {
            Some(text.clone())
        }
        _ => None,
    })
    .await;
    assert!(text.contains("network"), "the notice names what was asked: {text}");
    assert!(text.contains("declined"), "the notice says it was declined: {text}");
    assert!(text.contains("start a new job"), "the notice says what the user can do: {text}");
    assert_eq!(expect(&mut rx, message).await, "kestrel");
    assert_eq!(expect(&mut rx, turn_end).await, Outcome::Done);
    assert_no_problems(&spawner);
    adapter.shutdown().await;
}
