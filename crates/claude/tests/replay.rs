//! The adapter against the fake `claude` (tests/support/fake_claude.rs), which replays the
//! recorded sessions in tests/fixtures and some transcripts written after them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use yukioshi_agent_claude::ClaudeAdapter;
use yukioshi_agent_protocol::testing::PlainSpawner;
use yukioshi_agent_protocol::*;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-claude");
/// Longest wait for one event. A failing test stops here instead of hanging.
const EVENT_WAIT: Duration = Duration::from_secs(30);
const INIT_ID: &str = "REQ-INIT";

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The answer to `initialize`, for a transcript written by hand.
fn init_answer() -> String {
    format!(
        r#"< {{"type":"control_response","response":{{"subtype":"success","request_id":"{INIT_ID}","response":{{"models":[]}}}}}}"#
    )
}

fn init_request() -> String {
    format!(
        r#"> {{"type":"control_request","request_id":"{INIT_ID}","request":{{"subtype":"initialize"}}}}"#
    )
}

fn user_text(text: &str) -> String {
    format!(
        r#"> {{"type":"user","message":{{"role":"user","content":"{text}"}},"parent_tool_use_id":null}}"#
    )
}

fn session_init(id: &str) -> String {
    format!(
        r#"< {{"type":"system","subtype":"init","session_id":"{id}","model":"claude-haiku-5-5"}}"#
    )
}

fn result_done(text: &str) -> String {
    format!(
        r#"< {{"type":"result","subtype":"success","is_error":false,"result":"{text}","terminal_reason":"completed"}}"#
    )
}

fn transcript(lines: &[String]) -> String {
    lines.join("\n") + "\n"
}

struct Harness {
    dir: tempfile::TempDir,
    session: Box<dyn Session>,
    events: mpsc::Receiver<AdapterEvent>,
}

async fn open(transcript: &str, policy: Policy) -> Harness {
    open_with(transcript, policy, None, None).await
}

async fn open_with(
    transcript: &str,
    policy: Policy,
    resume: Option<String>,
    output_schema: Option<Value>,
) -> Harness {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(dir.path().join("transcript.jsonl"), transcript).expect("write transcript");
    let adapter =
        ClaudeAdapter::new(Arc::new(PlainSpawner), PathBuf::from(FAKE), dir.path().to_path_buf());
    let (sender, events) = mpsc::channel(256);
    let spec = SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: dir.path().to_path_buf(),
        model: Some("haiku".into()),
        effort: None,
        policy,
        output_schema,
        resume,
        instructions: None,
        job_tools: None,
    };
    let session = adapter.open(spec, sender).await.expect("the session opens");
    Harness { dir, session, events }
}

impl Harness {
    async fn next(&mut self) -> AdapterEvent {
        tokio::time::timeout(EVENT_WAIT, self.events.recv())
            .await
            .expect("an event within the wait")
            .expect("the events did not end")
    }

    /// Every event up to and including the first one for which `done` is true.
    async fn until(&mut self, done: impl Fn(&EventBody) -> bool) -> Vec<AdapterEvent> {
        let mut seen = Vec::new();
        loop {
            let event = self.next().await;
            let finished = done(&event.body);
            seen.push(event);
            if finished {
                return seen;
            }
        }
    }

    async fn turn(&mut self) -> Vec<AdapterEvent> {
        self.until(|body| matches!(body, EventBody::TurnEnd(_))).await
    }

    fn received(&self) -> Vec<Value> {
        let text =
            std::fs::read_to_string(self.dir.path().join("received.jsonl")).unwrap_or_default();
        text.lines().map(|line| serde_json::from_str(line).expect("a JSON line")).collect()
    }

    fn argv(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.path().join("argv.txt")).expect("argv.txt");
        text.lines().map(str::to_string).collect()
    }
}

fn deny() -> Answer {
    Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None }
}

fn allow(option: Option<&str>) -> Answer {
    Answer {
        decision: Decision::Allow,
        scope: Scope::Once,
        option: option.map(str::to_string),
        text: None,
    }
}

fn request_of(events: &[AdapterEvent]) -> Option<Request> {
    events.iter().find_map(|event| match &event.body {
        EventBody::Request(request) => Some(request.clone()),
        _ => None,
    })
}

fn turn_end_of(events: &[AdapterEvent]) -> TurnEnd {
    events
        .iter()
        .find_map(|event| match &event.body {
            EventBody::TurnEnd(end) => Some(end.clone()),
            _ => None,
        })
        .expect("a turn end")
}

fn messages(events: &[AdapterEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::Message { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn tool_calls(events: &[AdapterEvent]) -> Vec<ToolCall> {
    events
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::Tool(call) => Some(call.clone()),
            _ => None,
        })
        .collect()
}

fn notices(events: &[AdapterEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::Notice { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn request_closed(events: &[AdapterEvent]) -> Vec<(String, Option<Answer>)> {
    events
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::RequestClosed { id, answer } => Some((id.clone(), answer.clone())),
            _ => None,
        })
        .collect()
}

/// The recorded session of `01`: a plain turn, a command that needs permission, a usage request.
#[tokio::test]
async fn a_turn_streams_its_text_and_ends_done() {
    let mut h = open(&fixture("01-turn-permission-usage.jsonl"), Policy::default()).await;
    h.session.send("Reply with only the word hello.", SendMode::Queue).await.expect("sent");
    let events = h.turn().await;

    assert!(matches!(
        events.first().map(|event| &event.body),
        Some(EventBody::Started { native_session_id: Some(_), model: Some(_) })
    ));
    let streamed: String = events
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, "hello");
    assert_eq!(messages(&events), vec!["hello".to_string()]);
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    assert!(events.iter().any(|event| matches!(event.body, EventBody::Tokens(_))));
    assert!(h.session.native_session_id().is_some());

    let argv = h.argv();
    assert!(argv.contains(&"--permission-mode=default".to_string()));
    assert!(argv.contains(&"--setting-sources=user".to_string()));
    assert!(argv.contains(&"--model=haiku".to_string()));
    // The task text goes over stdin only, never on the command line.
    assert!(argv.iter().all(|arg| !arg.contains("Reply with only the word hello.")));
    let sent = h
        .received()
        .iter()
        .any(|line| line.to_string().contains("Reply with only the word hello."));
    assert!(sent, "the task text reaches claude over stdin");
    assert!(
        argv.iter().all(|arg| !arg.contains("bypassPermissions") && !arg.contains("dangerously"))
    );
    let settings = argv.iter().find_map(|arg| arg.strip_prefix("--settings=")).expect("settings");
    let settings: Value = serde_json::from_str(settings).expect("settings are JSON");
    assert_eq!(settings["sandbox"]["autoAllowBashIfSandboxed"], json!(false));
    assert!(settings["permissions"]["ask"].as_array().expect("ask").contains(&json!("Bash")));

    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_command_that_needs_permission_waits_for_the_answer() {
    let mut h = open(&fixture("01-turn-permission-usage.jsonl"), Policy::default()).await;
    h.session.send("Reply with only the word hello.", SendMode::Steer).await.expect("sent");
    h.turn().await;
    h.session
        .send(
            "Use Bash to run: echo hi-from-test > out.txt   Then reply with only the word done.",
            SendMode::Steer,
        )
        .await
        .expect("sent");
    let waiting = h.until(|body| matches!(body, EventBody::Request(_))).await;
    let request = request_of(&waiting).expect("a request");
    assert_eq!(request.kind, RequestKind::Permission);
    assert_eq!(request.action, Some(Action::Command));
    assert_eq!(request.target.as_deref(), Some("echo hi-from-test > out.txt"));

    h.session.answer(&request.id, allow(None)).await.expect("answered");
    let events = h.turn().await;
    let closed = request_closed(&events);
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].1.as_ref().map(|answer| answer.decision), Some(Decision::Allow));
    let calls = tool_calls(&events);
    assert_eq!(calls.last().map(|call| call.status), Some(ToolStatus::Done));
    assert_eq!(messages(&events), vec!["done".to_string()]);

    let answer =
        h.received().into_iter().find(|line| line["response"]["response"]["behavior"] == "allow");
    let answer = answer.expect("the allow was written");
    assert_eq!(answer["response"]["request_id"], json!(request.id));
    assert_eq!(
        answer["response"]["response"]["updatedInput"]["command"],
        "echo hi-from-test > out.txt"
    );
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_steered_message_joins_the_running_turn_after_its_tool_call() {
    let mut h = open(&fixture("09-steer-next.jsonl"), Policy::default()).await;
    h.session
        .send("Use Bash to run: echo slept > slept.txt; sleep 3; echo done. Then reply with only the word one.", SendMode::Steer)
        .await
        .expect("sent");
    h.until(|body| matches!(body, EventBody::Tool(_))).await;
    h.session
        .send("Instead of one, reply with only the word two.", SendMode::Steer)
        .await
        .expect("steered");

    let waiting = h.until(|body| matches!(body, EventBody::Request(_))).await;
    let request = request_of(&waiting).expect("a request");
    h.session.answer(&request.id, allow(None)).await.expect("answered");
    let events = h.turn().await;

    assert_eq!(messages(&events).last().map(String::as_str), Some("two"));
    let steering =
        h.received().into_iter().find(|line| line["priority"].is_string()).expect("steer line");
    assert_eq!(steering["priority"], "next");
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_queued_message_waits_for_the_turn_to_end() {
    let mut h = open(&fixture("12-queue-later.jsonl"), Policy::default()).await;
    h.session
        .send("Count from 1 to 5, one number per line, nothing else.", SendMode::Steer)
        .await
        .expect("sent");
    h.until(|body| matches!(body, EventBody::Text { .. })).await;
    h.session.send("Then reply with only the word later.", SendMode::Queue).await.expect("queued");

    let first = h.turn().await;
    let second = h.turn().await;
    assert_eq!(turn_end_of(&first).outcome, Outcome::Done);
    assert_eq!(messages(&second).last().map(String::as_str), Some("later"));
    let queued = h
        .received()
        .into_iter()
        .find(|line| line["priority"].is_string() && line["priority"] != "next");
    assert_eq!(queued.expect("queue line")["priority"], "later");
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn an_interrupt_ends_the_turn_as_interrupted() {
    let mut h = open(&fixture("10-interrupt.jsonl"), Policy::default()).await;
    h.session.send("Write a 400 word essay about rivers.", SendMode::Steer).await.expect("sent");
    h.until(|body| matches!(body, EventBody::Text { .. })).await;
    h.session.interrupt().await.expect("interrupted");
    let events = h.turn().await;

    assert_eq!(turn_end_of(&events).outcome, Outcome::Interrupted);
    assert!(notices(&events).iter().any(|text| text.contains("Request interrupted by user")));
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_resumed_session_keeps_its_id() {
    let recorded = fixture("03-resume.jsonl");
    let id = recorded
        .lines()
        .filter_map(|line| line.strip_prefix("< "))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|message| message["subtype"] == "init")
        .and_then(|message| message["session_id"].as_str().map(str::to_string))
        .expect("the recorded session id");
    let mut h = open_with(&recorded, Policy::default(), Some(id.clone()), None).await;
    h.session
        .send(
            "What was the first question I asked you in this session? Five words or fewer.",
            SendMode::Steer,
        )
        .await
        .expect("sent");
    let events = h.turn().await;

    assert!(h.argv().contains(&format!("--resume={id}")));
    assert_eq!(h.session.native_session_id().as_deref(), Some(id.as_str()));
    assert!(events.iter().any(|event| matches!(&event.body, EventBody::Started { native_session_id: Some(sid), .. } if *sid == id)));
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn structured_output_is_the_result_and_its_tool_is_not_shown() {
    let schema = json!({"type": "object", "properties": {"color": {"type": "string"}}, "required": ["color"]});
    let mut h =
        open_with(&fixture("04-structured.jsonl"), Policy::default(), None, Some(schema.clone()))
            .await;
    h.session.send("Name one primary color.", SendMode::Steer).await.expect("sent");
    let events = h.turn().await;

    assert_eq!(turn_end_of(&events).structured, Some(json!({"color": "Red"})));
    assert!(tool_calls(&events).iter().all(|call| call.name != "StructuredOutput"));
    assert!(tool_calls(&events).iter().all(|call| call.name != "unknown"));
    assert!(h.argv().iter().any(|arg| arg.starts_with("--json-schema=")));
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn subagent_messages_carry_the_parent_tool() {
    let mut h = open(&fixture("05-subagent.jsonl"), Policy::default()).await;
    h.session
        .send("Use the Agent tool to start a general-purpose subagent whose task is: reply with only the word sub-ok. Then reply to me with only its answer.", SendMode::Steer)
        .await
        .expect("sent");
    let mut events = h.turn().await;
    events.extend(h.turn().await);

    let agent =
        tool_calls(&events).into_iter().find(|call| call.name == "Agent").expect("the Agent call");
    let sub = events.iter().find_map(|event| match &event.body {
        EventBody::Message { text } if text == "sub-ok" => event.parent_tool.clone(),
        _ => None,
    });
    assert_eq!(sub.as_deref(), Some(agent.id.as_str()));
    assert!(notices(&events).iter().any(|text| text.contains("sub-ok")));
    let ends: Vec<Outcome> = events
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::TurnEnd(end) => Some(end.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(ends, vec![Outcome::Done, Outcome::Done]);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
/// A deny rule does not refuse the request in the adapter either: the engine refuses it, and the
/// adapter marks the tool call denied.
async fn a_denied_command_is_refused_by_the_engine_and_marked_denied() {
    let policy = Policy {
        rules: vec![PolicyRule {
            action: Action::Command,
            pattern: "echo nope *".into(),
            effect: Effect::Deny,
        }],
        ..Policy::default()
    };
    let mut h = open(&fixture("07-deny.jsonl"), policy).await;
    h.session
        .send(
            "Use Bash to run: echo nope > denied.txt   Then reply with only the word finished.",
            SendMode::Steer,
        )
        .await
        .expect("sent");
    let waiting = h.until(|body| matches!(body, EventBody::Request(_))).await;
    let asked = request_of(&waiting).expect("asked");
    h.session.answer(&asked.id, deny()).await.expect("answered");
    let events = h.turn().await;

    let closed = request_closed(&events);
    assert_eq!(
        closed.first().and_then(|(_, answer)| answer.as_ref()).map(|answer| answer.decision),
        Some(Decision::Deny),
        "the closed requests and the events: {closed:?} {events:?}"
    );
    assert!(tool_calls(&events).iter().any(|call| call.status == ToolStatus::Denied));
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_question_is_answered_with_the_chosen_option() {
    let mut h = open(&fixture("08-question.jsonl"), Policy::default()).await;
    h.session
        .send("Use the AskUserQuestion tool to ask me which color I prefer, with the options Red and Blue. Then reply with only the color I chose.", SendMode::Steer)
        .await
        .expect("sent");
    let waiting = h.until(|body| matches!(body, EventBody::Request(_))).await;
    let request = request_of(&waiting).expect("a question");
    assert_eq!(request.kind, RequestKind::Question);
    let labels: Vec<&str> = request.options.iter().map(|option| option.label.as_str()).collect();
    assert_eq!(labels, vec!["Red", "Blue"]);

    h.session.answer(&request.id, allow(Some("Red"))).await.expect("answered");
    let events = h.turn().await;
    assert_eq!(messages(&events).last().map(String::as_str), Some("Red"));
    let answer = h
        .received()
        .into_iter()
        .find(|line| line["response"]["response"]["updatedInput"]["answers"].is_object());
    let answers =
        &answer.expect("the answer was written")["response"]["response"]["updatedInput"]["answers"];
    assert_eq!(answers["Which color do you prefer?"], "Red");
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_question_reply_with_an_option_id_answers_with_that_option() {
    // A client that sends the chosen option as a reply, with no text, must still answer the
    // question with that option. Otherwise the session fails and restarts for one click.
    let mut h = open(&fixture("08-question.jsonl"), Policy::default()).await;
    h.session.send("Pick a color.", SendMode::Steer).await.expect("sent");
    let request = request_of(&h.until(|body| matches!(body, EventBody::Request(_))).await)
        .expect("a question");
    let reply = Answer {
        decision: Decision::Reply,
        scope: Scope::Once,
        option: Some("Red".into()),
        text: None,
    };
    h.session.answer(&request.id, reply).await.expect("answered");
    let events = h.turn().await;
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    let answer = h
        .received()
        .into_iter()
        .find(|line| line["response"]["response"]["updatedInput"]["answers"].is_object())
        .expect("the answer was written");
    assert_eq!(
        answer["response"]["response"]["updatedInput"]["answers"]["Which color do you prefer?"],
        "Red"
    );
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn garbage_output_becomes_notices_and_the_turn_goes_on() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("hi"),
        "< this is not json".to_string(),
        "< [1,2,3]".to_string(),
        r#"< {"type":"mystery","x":1}"#.to_string(),
        session_init("s-garbage"),
        r#"< {"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}"#.to_string(),
        result_done("ok"),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("hi", SendMode::Steer).await.expect("sent");
    let events = h.turn().await;

    let texts = notices(&events);
    assert!(texts.iter().any(|text| text.contains("this is not json")));
    assert!(texts.iter().any(|text| text.contains("[1,2,3]") || text.contains("not a message")));
    assert!(texts.iter().any(|text| text.contains("mystery")));
    assert_eq!(messages(&events), vec!["ok".to_string()]);
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_request_nobody_answers_is_closed_when_the_session_closes() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("build"),
        session_init("s-wait"),
        r#"< {"type":"control_request","request_id":"REQ-ASK","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"make build"},"tool_use_id":"toolu_wait"}}"#.to_string(),
        "!wait".to_string(),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("build", SendMode::Steer).await.expect("sent");
    let waiting = h.until(|body| matches!(body, EventBody::Request(_))).await;
    let request = request_of(&waiting).expect("the request");
    assert_eq!(request.id, "REQ-ASK");
    assert_eq!(request.action, Some(Action::Command));

    h.session.close(Duration::from_secs(5)).await.expect("closed");
    let rest = h.until(|body| matches!(body, EventBody::Exit { .. })).await;
    let closed: Vec<(String, bool)> =
        request_closed(&rest).into_iter().map(|(id, answer)| (id, answer.is_none())).collect();
    assert_eq!(closed, vec![("REQ-ASK".to_string(), true)]);
    assert!(rest.iter().all(
        |event| !matches!(&event.body, EventBody::TurnEnd(end) if end.outcome == Outcome::Done)
    ));
    assert!(matches!(
        rest.last().map(|event| &event.body),
        Some(EventBody::Exit { code: Some(0), .. })
    ));
}

#[tokio::test]
/// An allow rule of the opening policy does not answer the request in the adapter: the engine
/// answers it, and the test plays the engine.
async fn a_policy_allow_is_asked_of_the_engine_and_answered_by_it() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("ls"),
        session_init("s-allow"),
        r#"< {"type":"control_request","request_id":"REQ-LS","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls -la"},"tool_use_id":"toolu_ls"}}"#.to_string(),
        r#"> {"type":"control_response","response":{"subtype":"success","request_id":"REQ-LS","response":{"behavior":"allow","updatedInput":{"command":"ls -la"}}}}"#.to_string(),
        result_done("listed"),
    ];
    let policy = Policy {
        rules: vec![PolicyRule {
            action: Action::Command,
            pattern: "ls*".into(),
            effect: Effect::Allow,
        }],
        ..Policy::default()
    };
    let mut h = open(&transcript(&lines), policy).await;
    h.session.send("ls", SendMode::Steer).await.expect("sent");
    let waiting = h.until(|body| matches!(body, EventBody::Request(_))).await;
    let asked = request_of(&waiting).expect("asked");
    h.session.answer(&asked.id, allow(None)).await.expect("answered");
    let events = h.turn().await;

    let closed = request_closed(&events);
    assert_eq!(
        closed.first().and_then(|(_, answer)| answer.as_ref()).map(|answer| answer.decision),
        Some(Decision::Allow),
        "the turn's events: {events:?}"
    );
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn an_unsupported_request_from_claude_is_refused_and_the_turn_goes_on() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("hi"),
        session_init("s-hook"),
        r#"< {"type":"control_request","request_id":"REQ-HOOK","request":{"subtype":"hook_callback"}}"#.to_string(),
        r#"> {"type":"control_response","response":{"subtype":"error","request_id":"REQ-HOOK","error":"not supported by YukiOshi"}}"#.to_string(),
        result_done("hi"),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("hi", SendMode::Steer).await.expect("sent");
    let events = h.turn().await;

    assert!(notices(&events).iter().any(|text| text.contains("hook_callback")));
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

/// A call with two questions, as Claude Code sends it.
fn two_questions_call() -> String {
    let question = json!({"questions": [
        {"question": "A?", "header": "A", "options": [{"label": "x", "description": ""}], "multiSelect": false},
        {"question": "B?", "header": "B", "options": [{"label": "y", "description": ""}], "multiSelect": false}
    ]});
    format!(
        r#"< {{"type":"control_request","request_id":"REQ-TWO","request":{{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{question},"tool_use_id":"toolu_two"}}}}"#
    )
}

#[tokio::test]
async fn several_questions_at_once_are_asked_one_by_one_and_answered_in_one_reply() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("ask"),
        session_init("s-two"),
        two_questions_call(),
        r#"> {"type":"control_response","response":{"subtype":"success","request_id":"REQ-TWO","response":{"behavior":"allow","updatedInput":{"questions":[{"question":"A?","header":"A","options":[{"label":"x","description":""}],"multiSelect":false},{"question":"B?","header":"B","options":[{"label":"y","description":""}],"multiSelect":false}],"answers":{"A?":"x","B?":"y"}}}}}"#.to_string(),
        result_done("asked"),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("ask", SendMode::Steer).await.expect("sent");

    let first = request_of(&h.until(|body| matches!(body, EventBody::Request(_))).await)
        .expect("the first question");
    assert_eq!(first.detail.as_deref(), Some("A?"));
    h.session.answer(&first.id, allow(Some("x"))).await.expect("first answered");

    let second = request_of(&h.until(|body| matches!(body, EventBody::Request(_))).await)
        .expect("the second question");
    assert_eq!(second.detail.as_deref(), Some("B?"));
    assert_ne!(second.id, first.id);
    h.session.answer(&second.id, allow(Some("y"))).await.expect("second answered");

    let events = h.turn().await;
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn declining_one_of_several_questions_denies_the_call_and_closes_the_others() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("ask"),
        session_init("s-three"),
        two_questions_call(),
        r#"> {"type":"control_response","response":{"subtype":"success","request_id":"REQ-TWO","response":{"behavior":"deny","message":"The user declined to answer."}}}"#.to_string(),
        result_done("declined"),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("ask", SendMode::Steer).await.expect("sent");
    let first = request_of(&h.until(|body| matches!(body, EventBody::Request(_))).await)
        .expect("the first question");
    let second_id = "REQ-TWO-2";
    h.session.answer(&first.id, deny()).await.expect("declined");

    let events = h.turn().await;
    let closed = request_closed(&events);
    assert!(
        closed.iter().any(|(id, answer)| id == second_id && answer.is_none()),
        "closed: {closed:?}, the turn's events: {events:?}"
    );
    assert!(
        closed.iter().any(|(id, answer)| *id == first.id && answer.is_some()),
        "closed: {closed:?}, the turn's events: {events:?}"
    );
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_sign_in_that_claude_refuses_ends_the_turn_with_the_next_step() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("hi"),
        session_init("s-out"),
        r#"< {"type":"assistant","message":{"content":[]},"error":"authentication_failed"}"#.to_string(),
        r#"< {"type":"system","subtype":"api_retry","attempt":1,"max_retries":3,"error_status":401,"error":"authentication_failed"}"#.to_string(),
        r#"< {"type":"result","subtype":"error_during_execution","is_error":true,"api_error_status":401,"errors":["Invalid bearer token"]}"#.to_string(),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("hi", SendMode::Steer).await.expect("sent");
    let events = h.turn().await;

    let end = turn_end_of(&events);
    assert_eq!(end.outcome, Outcome::Failed);
    let error = end.error.expect("an error text");
    assert!(error.contains("/login") && error.contains("sign in"), "{error}");
    assert!(notices(&events).iter().any(|text| text.contains("/login")));
    h.session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn a_process_that_exits_before_it_answers_fails_to_open() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(dir.path().join("transcript.jsonl"), "!exit 3\n").expect("transcript");
    let adapter =
        ClaudeAdapter::new(Arc::new(PlainSpawner), PathBuf::from(FAKE), dir.path().to_path_buf());
    let (sender, _events) = mpsc::channel(8);
    let spec = SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: dir.path().to_path_buf(),
        model: None,
        effort: None,
        policy: Policy::default(),
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    };
    assert!(adapter.open(spec, sender).await.is_err());
}

#[tokio::test]
async fn usage_is_read_without_a_turn() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(dir.path().join("transcript.jsonl"), fixture("06-usage-only.jsonl"))
        .expect("transcript");
    let adapter =
        ClaudeAdapter::new(Arc::new(PlainSpawner), PathBuf::from(FAKE), dir.path().to_path_buf());
    let report = adapter.usage().await.expect("usage");

    assert_eq!(report.agent, AgentKind::Claude);
    let five_hours =
        report.windows.iter().find(|window| window.name == "5 hours").expect("5 hours");
    let used = recorded_five_hour_use(&fixture("06-usage-only.jsonl"));
    assert_eq!(five_hours.percent_left, (100.0 - used) as f32);
    assert!(report.note.is_none());
}

/// The `utilization_precise` of the five-hour window in the recorded answer.
fn recorded_five_hour_use(recorded: &str) -> f64 {
    recorded
        .lines()
        .filter_map(|line| line.strip_prefix("< "))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|message| {
            let limits = &message["response"]["response"]["rate_limits"];
            limits["five_hour"]["utilization_precise"].as_f64()
        })
        .expect("the recorded five-hour use")
}

#[tokio::test]
async fn probe_reads_the_version_and_the_models_without_a_turn() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(dir.path().join("transcript.jsonl"), fixture("06-usage-only.jsonl"))
        .expect("transcript");
    let adapter =
        ClaudeAdapter::new(Arc::new(PlainSpawner), PathBuf::from(FAKE), dir.path().to_path_buf());
    let info = adapter.probe().await.expect("probe");

    assert_eq!(info.kind, AgentKind::Claude);
    assert!(info.version.as_deref().unwrap_or_default().starts_with("2."));
    assert!(info.models.iter().any(|model| model.id == "haiku"));
    assert!(info.abilities.permission_requests && info.abilities.steer);
    assert!(info.problem.is_none());
}

/// Runs the installed `claude`, named by YUKIOSHI_TEST_CLAUDE. It costs no quota: the session
/// starts, the version, the models and the usage are read, and no message is sent.
#[tokio::test]
#[ignore = "needs the installed claude: set YUKIOSHI_TEST_CLAUDE to its path"]
async fn the_installed_claude_answers_probe_and_usage() {
    let program = std::env::var_os("YUKIOSHI_TEST_CLAUDE")
        .expect("set YUKIOSHI_TEST_CLAUDE to the path of the claude program");
    let dir = tempfile::tempdir().expect("a temporary folder");
    let adapter = ClaudeAdapter::new(
        Arc::new(PlainSpawner),
        PathBuf::from(program),
        dir.path().to_path_buf(),
    );

    let info = adapter.probe().await.expect("probe");
    assert!(info.version.is_some());
    assert!(!info.models.is_empty());
    let report = adapter.usage().await.expect("usage");
    assert_eq!(report.agent, AgentKind::Claude);
}

/// One real turn with the installed `claude` and the haiku model, which costs a few cents. Every
/// request that is still open is allowed once. Returns the events, and the requests the test
/// answered itself, which are those the policy did not decide.
async fn real_turn(prompt: &str, policy: Policy) -> (Vec<AdapterEvent>, Vec<Request>) {
    let program = std::env::var_os("YUKIOSHI_TEST_CLAUDE")
        .expect("set YUKIOSHI_TEST_CLAUDE to the path of the claude program");
    let dir = tempfile::tempdir().expect("a temporary folder");
    let adapter = ClaudeAdapter::new(
        Arc::new(PlainSpawner),
        PathBuf::from(program),
        dir.path().to_path_buf(),
    );
    let (sender, mut events) = mpsc::channel(256);
    let spec = SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: dir.path().to_path_buf(),
        model: Some("haiku".into()),
        effort: None,
        policy,
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    };
    let session = adapter.open(spec, sender).await.expect("the session opens");
    session.send(prompt, SendMode::Steer).await.expect("sent");

    let mut seen = Vec::new();
    let mut answered = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(120), events.recv())
            .await
            .expect("an event within the wait")
            .expect("the events did not end");
        if let EventBody::Request(request) = &event.body {
            // A request the policy decided is closed already, and answering it is refused.
            if session.answer(&request.id, allow(None)).await.is_ok() {
                answered.push(request.clone());
            }
        }
        let finished = matches!(event.body, EventBody::TurnEnd(_));
        seen.push(event);
        if finished {
            break;
        }
    }
    session.close(Duration::from_secs(5)).await.expect("closed");
    (seen, answered)
}

#[tokio::test]
#[ignore = "spends a little quota: set YUKIOSHI_TEST_CLAUDE to the installed claude"]
async fn the_installed_claude_asks_for_permission_and_ends_the_turn() {
    let (events, answered) = real_turn(
        "Use Bash to run: echo check > check.txt. Then reply with only the word done.",
        Policy::default(),
    )
    .await;
    assert!(answered.iter().any(|request| request.action == Some(Action::Command)));
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
}

/// An allow rule that matches the command must not stop the request: the settings put every
/// Bash call in `ask`, which Claude Code applies before allow rules.
#[tokio::test]
#[ignore = "spends a little quota: set YUKIOSHI_TEST_CLAUDE to the installed claude"]
async fn the_installed_claude_still_asks_when_an_allow_rule_matches() {
    let policy = Policy {
        rules: vec![PolicyRule {
            action: Action::Command,
            pattern: "*".into(),
            effect: Effect::Allow,
        }],
        ..Policy::default()
    };
    let (events, answered) = real_turn(
        "Use Bash to run: echo check > check.txt. Then reply with only the word done.",
        policy,
    )
    .await;
    let asked = answered
        .iter()
        .any(|request| request.target.as_deref().unwrap_or_default().contains("check.txt"));
    assert!(asked, "the allow rule skipped the request for the redirect");
    assert_eq!(turn_end_of(&events).outcome, Outcome::Done);
}

#[tokio::test]
async fn a_process_that_ends_in_the_middle_of_a_turn_leaves_the_restart_to_the_engine() {
    let lines = [
        init_request(),
        init_answer(),
        user_text("hi"),
        session_init("s-crash"),
        r#"< {"type":"assistant","message":{"content":[{"type":"text","text":"partial"}]}}"#
            .to_string(),
        "!exit 1".to_string(),
    ];
    let mut h = open(&transcript(&lines), Policy::default()).await;
    h.session.send("hi", SendMode::Steer).await.expect("sent");
    let events = h.until(|body| matches!(body, EventBody::Exit { .. })).await;

    // The engine restarts a job whose agent exits in a turn. A failed turn here would end the job.
    assert!(!events.iter().any(|event| matches!(event.body, EventBody::TurnEnd(_))));
    let Some(EventBody::Exit { reason, .. }) = events.last().map(|event| &event.body) else {
        panic!("the exit comes last");
    };
    assert!(reason.as_deref().unwrap_or_default().contains("ended before the turn finished"));
}

/// A missing `claude` binary is "not installed" for every call, not a bare I/O error that
/// the engine would retry as a crashed agent.
#[tokio::test]
async fn a_missing_binary_is_not_installed_for_usage() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = ClaudeAdapter::new(
        Arc::new(PlainSpawner),
        PathBuf::from("/nonexistent/yukioshi-missing-claude"),
        dir.path().to_path_buf(),
    );
    match adapter.usage().await {
        Err(AgentError::NotInstalled(name)) => assert_eq!(name, "claude"),
        other => panic!("expected NotInstalled, got {:?}", other.map(|_| "a report")),
    }
}

/// The same for opening a job: a missing binary must not look like a crashed agent to the engine.
#[tokio::test]
async fn a_missing_binary_is_not_installed_for_open() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = ClaudeAdapter::new(
        Arc::new(PlainSpawner),
        PathBuf::from("/nonexistent/yukioshi-missing-claude"),
        dir.path().to_path_buf(),
    );
    let spec = SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: dir.path().to_path_buf(),
        model: None,
        effort: None,
        policy: Policy::default(),
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    };
    let (sender, _events) = mpsc::channel(64);
    match adapter.open(spec, sender).await {
        Err(AgentError::NotInstalled(name)) => assert_eq!(name, "claude"),
        other => panic!("expected NotInstalled, got {:?}", other.map(|_| "a session")),
    }
}

/// A job folder and the adapter's scratch folder for the `claude --help` probe. The probe reads
/// the transcript of the scratch folder, so `help` is what that transcript prints.
fn job_with_help(help: Option<&str>) -> (tempfile::TempDir, tempfile::TempDir, ClaudeAdapter) {
    let scratch = tempfile::tempdir().expect("a temporary folder");
    if let Some(help) = help {
        std::fs::write(scratch.path().join("transcript.jsonl"), format!("< {help}\n"))
            .expect("transcript");
    }
    let job = tempfile::tempdir().expect("a job folder");
    let adapter = ClaudeAdapter::new(
        Arc::new(PlainSpawner),
        PathBuf::from(FAKE),
        scratch.path().to_path_buf(),
    );
    (scratch, job, adapter)
}

fn job_spec(session: &Path, job: &Path, instructions: &str) -> SessionSpec {
    SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: session.to_path_buf(),
        model: None,
        effort: None,
        policy: Policy::default(),
        output_schema: None,
        resume: None,
        instructions: Some(instructions.to_string()),
        job_tools: Some(JobToolsPlan {
            program: PathBuf::from(FAKE),
            endpoint: job.join("job.sock"),
            folder: job.to_path_buf(),
            secret: "secret-value".into(),
            child: false,
        }),
    }
}

fn open_session_folder() -> tempfile::TempDir {
    let session = tempfile::tempdir().expect("a session folder");
    let handshake = transcript(&[init_request(), init_answer()]);
    std::fs::write(session.path().join("transcript.jsonl"), handshake).expect("transcript");
    session
}

#[tokio::test]
async fn instructions_go_in_a_file_of_the_job_when_claude_reads_one() {
    let help = "  --append-system-prompt[-file] <prompt>  Add text to the end of the default";
    let (_scratch, job, adapter) = job_with_help(Some(help));
    let session_dir = open_session_folder();
    let text = "Be brief. ".repeat(700);
    let spec = job_spec(session_dir.path(), job.path(), &text);
    let (sender, _events) = mpsc::channel(8);
    let session = adapter.open(spec, sender).await.expect("the session opens");

    let argv_text = std::fs::read_to_string(session_dir.path().join("argv.txt")).expect("argv");
    let argv: Vec<&str> = argv_text.lines().collect();
    let file = job.path().join("system-prompt.txt");
    let flag = format!("--append-system-prompt-file={}", file.display());
    assert!(argv.contains(&flag.as_str()), "{argv:?}");
    assert!(argv.iter().all(|arg| !arg.contains("Be brief.")), "no text in arguments");
    assert_eq!(std::fs::read_to_string(&file).expect("the file"), text);
    session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn short_instructions_go_on_the_command_line_when_claude_reads_no_file() {
    let (_scratch, job, adapter) = job_with_help(None);
    let session_dir = open_session_folder();
    let spec = job_spec(session_dir.path(), job.path(), "Be brief.");
    let (sender, _events) = mpsc::channel(8);
    let session = adapter.open(spec, sender).await.expect("the session opens");

    let argv_text = std::fs::read_to_string(session_dir.path().join("argv.txt")).expect("argv");
    assert!(argv_text.lines().any(|arg| arg == "--append-system-prompt=Be brief."));
    assert!(!job.path().join("system-prompt.txt").exists(), "no file without the flag");
    session.close(Duration::from_secs(5)).await.expect("closed");
}

#[tokio::test]
async fn long_instructions_without_a_file_flag_are_a_clear_error() {
    let (_scratch, job, adapter) = job_with_help(None);
    let session_dir = open_session_folder();
    let spec = job_spec(session_dir.path(), job.path(), &"Be brief. ".repeat(700));
    let (sender, _events) = mpsc::channel(8);
    let error = adapter.open(spec, sender).await.err().expect("refused");
    assert!(error.to_string().contains("7000 bytes"), "{error}");
    assert!(!session_dir.path().join("argv.txt").exists(), "nothing was started");
}
