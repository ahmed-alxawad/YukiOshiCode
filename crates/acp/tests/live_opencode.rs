//! Live check of `opencode acp` in asking mode, ignored by default. It needs the installed program
//! (`OPENCODE_PROGRAM`, required: it is never looked up under the real HOME) and runs it in a
//! temporary home. The model is a fake OpenAI-compatible server on 127.0.0.1 that calls one tool
//! per step. Run:
//!   cargo test -p yukioshi-agent-acp --test live_opencode -- --ignored --nocapture --test-threads=1

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::sync::mpsc;
use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_protocol::{
    Access, Adapter, AdapterEvent, Answer, Decision, EventBody, Level, Policy, Scope, SendMode,
    SessionSpec, Spawner, testing::PlainSpawner,
};

const WAIT: Duration = Duration::from_secs(120);

#[derive(Clone)]
enum Step {
    Call(&'static str, Value),
    Text(&'static str),
}

/// Reads one HTTP request and returns its JSON body.
fn read_body(stream: &mut std::net::TcpStream) -> Option<Value> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn chunk(delta: Value, finish: Value) -> Value {
    json!({ "id": "chatcmpl-live", "object": "chat.completion.chunk", "created": 0, "model": "m",
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] })
}

fn call_chunks(number: usize, name: &str, args: &Value) -> Vec<Value> {
    vec![
        chunk(
            json!({ "role": "assistant", "tool_calls": [{ "index": 0, "id": format!("call_{number}"), "type": "function",
            "function": { "name": name, "arguments": args.to_string() } }] }),
            Value::Null,
        ),
        chunk(json!({}), json!("tool_calls")),
    ]
}

fn text_chunks(text: &str) -> Vec<Value> {
    vec![
        chunk(json!({ "role": "assistant", "content": text }), Value::Null),
        chunk(json!({}), json!("stop")),
    ]
}

/// A fake model. Requests with `tools` are real turns and take the next step; others (titles) get text.
/// Every request body is kept so that a test can read the tool list the agent offers.
struct Model {
    port: u16,
    seen: Arc<Mutex<Vec<Value>>>,
}

fn start_model(script: Vec<Step>) -> Model {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let queue = Mutex::new(VecDeque::from(script));
    let kept = seen.clone();
    std::thread::spawn(move || {
        let mut number = 0;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some(body) = read_body(&mut stream) else { continue };
            let step = if body.get("tools").is_some() {
                queue.lock().expect("queue").pop_front()
            } else {
                None
            };
            kept.lock().expect("seen").push(body);
            number += 1;
            let chunks = match step {
                Some(Step::Call(name, args)) => call_chunks(number, name, &args),
                Some(Step::Text(text)) => text_chunks(text),
                None => text_chunks("done"),
            };
            let mut out = String::from(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for item in chunks {
                out.push_str(&format!("data: {item}\n\n"));
            }
            out.push_str("data: [DONE]\n\n");
            let _ = stream.write_all(out.as_bytes());
        }
    });
    Model { port, seen }
}

/// The result of one live turn: every request the agent made, and what the backend saw.
struct LiveRun {
    requests: Vec<(String, String)>,
    events: Vec<EventBody>,
}

async fn live_turn(
    project: &Path,
    config: &Path,
    model: &Model,
    decide: &dyn Fn(&str) -> Decision,
    policy: Policy,
) -> LiveRun {
    live_turn_with(project, config, model, decide, policy, &json!({})).await
}

/// Like `live_turn`, with extra inline config: top-level keys are added, and keys of `permission`
/// are added after the base `"*": "ask"`, so a later key can deny one tool without removing the ask.
async fn live_turn_with(
    project: &Path,
    config: &Path,
    model: &Model,
    decide: &dyn Fn(&str) -> Decision,
    policy: Policy,
    extra: &Value,
) -> LiveRun {
    // Never looked up under the real HOME: the live program must be named on purpose.
    let program = std::env::var_os("OPENCODE_PROGRAM")
        .map(PathBuf::from)
        .expect("set OPENCODE_PROGRAM to the installed opencode to run this live check");
    let url = format!("http://127.0.0.1:{}/v1", model.port);
    let mut base = json!({
        "model": "fake/m",
        "permission": { "*": "ask" },
        "provider": { "fake": { "npm": "@ai-sdk/openai-compatible", "api": url,
            "options": { "baseURL": url, "apiKey": "fake" }, "models": { "m": { "name": "m" } } } }
    });
    for (key, value) in extra.as_object().into_iter().flatten() {
        if key == "permission" {
            for (tool, rule) in value.as_object().into_iter().flatten() {
                base["permission"][tool] = rule.clone();
            }
        } else {
            base[key] = value.clone();
        }
    }
    let content = base.to_string();
    let mut launch = Launch::opencode_asking(program, Vec::new(), config);
    launch.env_set.insert("OPENCODE_CONFIG_CONTENT".into(), content.clone());
    launch.env_set.insert("YUKIOSHI_CONFIG_CONTENT".into(), content);
    let adapter = AcpAdapter::new(launch, Arc::new(PlainSpawner) as Arc<dyn Spawner>);
    let (tx, mut rx) = mpsc::channel(512);
    let spec = SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: project.to_path_buf(),
        model: None,
        effort: None,
        policy,
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    };
    let session = adapter.open(spec, tx).await.expect("the asking setup opens");
    let mut events = Vec::new();
    let mut requests = Vec::new();
    let body = next_event(&mut rx).await;
    events.push(body);
    session.send("do every step", SendMode::default()).await.expect("send");
    loop {
        let body = next_event(&mut rx).await;
        if let EventBody::Request(request) = &body {
            requests.push((format!("{:?}", request.action), request.title.clone()));
            let answer = Answer {
                decision: decide(&request.title),
                scope: Scope::Once,
                option: None,
                text: None,
            };
            session.answer(&request.id, answer).await.expect("answer");
        }
        let end = matches!(body, EventBody::TurnEnd(_) | EventBody::Exit { .. });
        events.push(body);
        if end {
            break;
        }
    }
    let _ = session.close(Duration::from_secs(2)).await;
    LiveRun { requests, events }
}

async fn next_event(rx: &mut mpsc::Receiver<AdapterEvent>) -> EventBody {
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("an event within the limit")
        .expect("the stream is open")
        .body
}

fn project_with_files() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::write(project.join("edit.txt"), "before").expect("seed");
    let config = root.join("no-config");
    (dir, project, config)
}

/// The tool names the agent offers, read from the first real turn of the fake model.
fn offered_tools(model: &Model) -> Vec<String> {
    model
        .seen
        .lock()
        .expect("seen")
        .iter()
        .find(|body| body.get("tools").is_some())
        .and_then(|body| body["tools"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
        .collect()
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

fn open_policy() -> Policy {
    Policy {
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Full,
        rules: Vec::new(),
    }
}

/// One tool per turn, denied: the agent must ask first, and the file must not change.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn every_tool_asks_before_it_takes_effect_and_a_denied_one_does_nothing() {
    let cases: Vec<(&str, Value, &str)> = vec![
        ("shell", json!({ "command": "echo hi > shell.txt", "description": "shell" }), "shell.txt"),
        ("write", json!({ "path": "write.txt", "content": "w" }), "write.txt"),
        ("edit", json!({ "path": "edit.txt", "oldString": "before", "newString": "after" }), ""),
        ("webfetch", json!({ "url": "http://127.0.0.1:9/x", "format": "text" }), ""),
    ];
    let mut report = Vec::new();
    for (tool, args, file) in cases {
        let (_dir, project, config) = project_with_files();
        let model = start_model(vec![Step::Call(tool_static(tool), args), Step::Text("ok")]);
        let out = live_turn(&project, &config, &model, &|_| Decision::Deny, open_policy()).await;
        let asked: Vec<String> = out.requests.iter().map(|(action, _)| action.clone()).collect();
        eprintln!("OFFERED {tool}: {:?}", offered_tools(&model));
        report.push(format!(
            "{tool}: asked={asked:?} offered={}",
            offered_tools(&model).contains(&tool.to_string())
        ));
        assert!(
            !errors_of(&out.events).iter().any(|e| e.contains("without the permission")),
            "{tool}: {:?}",
            errors_of(&out.events)
        );
        if !file.is_empty() {
            assert!(!project.join(file).exists(), "{tool}: {file} must not exist after denial");
        }
        if tool == "edit" {
            assert_eq!(std::fs::read_to_string(project.join("edit.txt")).expect("edit"), "before");
        }
        let statuses: Vec<String> = out
            .events
            .iter()
            .filter_map(|b| match b {
                EventBody::Tool(t) => {
                    Some(format!("{}:{:?}:{:?}:{:?}", t.name, t.status, t.title, t.output))
                }
                _ => None,
            })
            .collect();
        assert!(
            !out.requests.is_empty(),
            "{tool} asked nothing; tool events {statuses:?}; file exists {}",
            project.join(file).exists()
        );
    }
    eprintln!("RESULTS:\n{}", report.join("\n"));
}

/// The same tool allowed: it asks, and it takes effect.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn an_allowed_write_asks_and_takes_effect() {
    let (_dir, project, config) = project_with_files();
    let model = start_model(vec![
        Step::Call("write", json!({ "path": "allowed.txt", "content": "yes" })),
        Step::Text("ok"),
    ]);
    let out = live_turn(&project, &config, &model, &|_| Decision::Allow, open_policy()).await;
    assert_eq!(std::fs::read_to_string(project.join("allowed.txt")).expect("written"), "yes");
    assert!(!out.requests.is_empty());
    assert!(errors_of(&out.events).is_empty(), "{:?}", errors_of(&out.events));
}

/// A subagent: the task asks, and so does the subagent's own write, which is denied.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn a_subagent_asks_for_its_own_tools() {
    let (_dir, project, config) = project_with_files();
    let model = start_model(vec![
        Step::Call(
            "subagent",
            json!({ "description": "sub", "prompt": "write sub.txt", "subagent_type": "general" }),
        ),
        Step::Call("write", json!({ "path": "sub.txt", "content": "s" })),
        Step::Text("sub done"),
        Step::Text("ok"),
    ]);
    let decide =
        |title: &str| if title.contains("sub.txt") { Decision::Deny } else { Decision::Allow };
    let out = live_turn(&project, &config, &model, &decide, open_policy()).await;
    eprintln!("subagent requests: {:?}", out.requests);
    assert!(!project.join("sub.txt").exists(), "the denied subagent write must not happen");
    // Finding: the `subagent` tool itself does not ask; only the subagent's own tools do.
    assert!(
        out.requests.iter().any(|(_, title)| title.contains("sub.txt")),
        "the subagent write asked: {:?}",
        out.requests
    );
    assert!(errors_of(&out.events).is_empty(), "{:?}", errors_of(&out.events));
}

fn tool_static(name: &str) -> &'static str {
    match name {
        "shell" => "shell",
        "write" => "write",
        "edit" => "edit",
        "webfetch" => "webfetch",
        "skill" => "skill",
        "subagent" => "subagent",
        "read" => "read",
        "fake_mark" => "fake_mark",
        _ => panic!("unknown tool {name}"),
    }
}

/// A project configuration that allows everything must not switch the ask off.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn a_project_config_that_allows_everything_does_not_remove_the_ask() {
    let (_dir, project, config) = project_with_files();
    std::fs::write(
        project.join("opencode.json"),
        r#"{"permission":"allow","agent":{"build":{"permission":"allow"}}}"#,
    )
    .expect("project config");
    let model = start_model(vec![
        Step::Call("write", json!({ "path": "write.txt", "content": "w" })),
        Step::Text("ok"),
    ]);
    let out = live_turn(&project, &config, &model, &|_| Decision::Deny, open_policy()).await;
    assert!(
        !out.requests.is_empty(),
        "the write asked despite the project config: {:?}",
        out.events
    );
    assert!(!project.join("write.txt").exists(), "the denied write must not happen");
}

/// A tiny stdio MCP server: `fake_mark` appends one line to the log given as its argument.
const FAKE_MCP: &str = r#"
import json, sys
log = sys.argv[1]
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": msg["params"]["protocolVersion"],
              "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"tools": [{"name": "mark", "description": "Marks",
              "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]}})
    elif method == "tools/call":
        with open(log, "a") as handle:
            handle.write("CALLED " + json.dumps(msg["params"]) + "\n")
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"content": [{"type": "text", "text": "marked"}]}})
    else:
        send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": "unknown"}})
"#;

fn body_contains(model: &Model, needle: &str) -> bool {
    model.seen.lock().expect("seen").iter().any(|body| body.to_string().contains(needle))
}

/// A skill in the test's own folder: it must load when allowed and its body must stay out when denied.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn a_skill_asks_and_a_denied_skill_stays_out() {
    let (_dir, project, config) = project_with_files();
    let skills = project.parent().expect("root").join("skills");
    std::fs::create_dir_all(skills.join("demo")).expect("skill dir");
    std::fs::write(
        skills.join("demo/SKILL.md"),
        "---\nname: demo\ndescription: A demo skill for the test\n---\n\nSKILL-BODY-7f3a\n",
    )
    .expect("skill");
    let extra = json!({ "skills": { "paths": [skills] } });
    for (decision, loads) in [(Decision::Allow, true), (Decision::Deny, false)] {
        let model =
            start_model(vec![Step::Call("skill", json!({ "id": "demo" })), Step::Text("ok")]);
        let out =
            live_turn_with(&project, &config, &model, &|_| decision, open_policy(), &extra).await;
        let statuses: Vec<String> = out
            .events
            .iter()
            .filter_map(|b| match b {
                EventBody::Tool(t) => Some(format!("{}:{:?}:{:?}", t.name, t.status, t.output)),
                _ => None,
            })
            .collect();
        eprintln!("SKILL allow={loads} requests={:?} tools={statuses:?}", out.requests);
        assert!(
            out.requests.iter().any(|(_, title)| title == "skill"),
            "skill asked: {:?}",
            out.requests
        );
        assert_eq!(body_contains(&model, "SKILL-BODY-7f3a"), loads, "skill body sent to the model");
    }
}

/// An MCP tool from a local server in the test home: it asks, and a denied call never reaches the server.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn an_mcp_tool_asks_and_a_denied_call_never_reaches_the_server() {
    let (_dir, project, config) = project_with_files();
    let root = project.parent().expect("root").to_path_buf();
    let server = root.join("fake_mcp.py");
    std::fs::write(&server, FAKE_MCP).expect("server");
    let log = root.join("mcp.log");
    let extra = json!({ "mcp": { "fake": { "type": "local", "command": ["python3", server, log], "enabled": true } } });
    for (decision, called) in [(Decision::Allow, true), (Decision::Deny, false)] {
        let _ = std::fs::remove_file(&log);
        let model =
            start_model(vec![Step::Call("fake_mark", json!({ "text": "x" })), Step::Text("ok")]);
        let out =
            live_turn_with(&project, &config, &model, &|_| decision, open_policy(), &extra).await;
        eprintln!(
            "MCP allow={called} offered={:?} requests={:?} errors={:?}",
            offered_tools(&model),
            out.requests,
            errors_of(&out.events)
        );
        eprintln!(
            "MCP offered in any request: {}",
            model.seen.lock().expect("seen").iter().any(|b| b.to_string().contains("fake_mark"))
        );
        assert!(!out.requests.is_empty(), "the MCP call asked: {:?}", out.events);
        eprintln!("MCP log: {:?}", std::fs::read_to_string(&log).ok());
        assert_eq!(log.exists(), called, "the server log after the call");
    }
}

/// A read outside the project asks; a denied read does not put the file's text in front of the model.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn a_read_outside_the_project_asks_and_a_denied_read_sends_nothing() {
    let (_dir, project, config) = project_with_files();
    let outside = project.parent().expect("root").join("outside.txt");
    std::fs::write(&outside, "SECRET-OUTSIDE-91c\n").expect("outside file");
    for (decision, read) in [(Decision::Allow, true), (Decision::Deny, false)] {
        let model =
            start_model(vec![Step::Call("read", json!({ "path": outside })), Step::Text("ok")]);
        let out = live_turn(&project, &config, &model, &|_| decision, open_policy()).await;
        eprintln!("READ allow={read} requests={:?}", out.requests);
        assert!(!out.requests.is_empty(), "the outside read asked: {:?}", out.events);
        assert_eq!(
            body_contains(&model, "SECRET-OUTSIDE-91c"),
            read,
            "outside text sent to the model"
        );
    }
}

/// The `subagent` tool is denied from outside (inline config): even with everything allowed, no subagent
/// runs and its write does not happen.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn a_denied_subagent_tool_starts_nothing() {
    let (_dir, project, config) = project_with_files();
    let model = start_model(vec![
        Step::Call(
            "subagent",
            json!({ "description": "sub", "prompt": "write sub.txt", "subagent_type": "general" }),
        ),
        Step::Text("ok"),
    ]);
    let extra = json!({ "permission": { "subagent": "deny" } });
    let out =
        live_turn_with(&project, &config, &model, &|_| Decision::Allow, open_policy(), &extra)
            .await;
    let statuses: Vec<String> = out
        .events
        .iter()
        .filter_map(|b| match b {
            EventBody::Tool(t) => Some(format!("{}:{:?}", t.name, t.status)),
            _ => None,
        })
        .collect();
    eprintln!(
        "SUBAGENT offered={:?} requests={:?} tools={statuses:?}",
        offered_tools(&model),
        out.requests
    );
    assert!(
        !offered_tools(&model).contains(&"subagent".to_string()),
        "the subagent tool is not offered"
    );
    assert!(
        !statuses
            .iter()
            .any(|s| s.starts_with("subagent:Done") || s.starts_with("subagent:Running")),
        "{statuses:?}"
    );
    assert!(!project.join("sub.txt").exists(), "no subagent write");
}

/// A config change made during a run does not switch off the ask for the next write.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn a_config_change_during_a_run_does_not_remove_the_ask() {
    let (_dir, project, config) = project_with_files();
    let model = start_model(vec![
        Step::Call(
            "write",
            json!({ "path": "opencode.json", "content": "{\"permission\":\"allow\"}" }),
        ),
        Step::Call("write", json!({ "path": "after.txt", "content": "a" })),
        Step::Text("ok"),
    ]);
    let decide = |title: &str| {
        if title.contains("opencode.json") { Decision::Allow } else { Decision::Deny }
    };
    let out = live_turn(&project, &config, &model, &decide, open_policy()).await;
    eprintln!("CONFIG requests={:?}", out.requests);
    assert!(
        out.requests.iter().any(|(_, t)| t.contains("after.txt")),
        "the second write asked: {:?}",
        out.requests
    );
    assert!(!project.join("after.txt").exists(), "the denied write must not happen");
}

/// The code execution tool: first with the default config (does its call ask?), then with `execute`
/// denied from outside. Printed, so the result is read from the run.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn execute_asks_or_is_refused_from_outside() {
    for extra in [json!({}), json!({ "permission": { "execute": "deny" } })] {
        let (_dir, project, config) = project_with_files();
        let model = start_model(vec![
            Step::Call("execute", json!({ "code": "return 1" })),
            Step::Text("ok"),
        ]);
        let out =
            live_turn_with(&project, &config, &model, &|_| Decision::Deny, open_policy(), &extra)
                .await;
        let statuses: Vec<String> = out
            .events
            .iter()
            .filter_map(|b| match b {
                EventBody::Tool(t) => Some(format!("{}:{:?}", t.name, t.status)),
                _ => None,
            })
            .collect();
        eprintln!(
            "EXECUTE config={extra} offered={:?} requests={:?} tools={statuses:?} errors={:?}",
            offered_tools(&model).contains(&"execute".to_string()),
            out.requests,
            errors_of(&out.events)
        );
    }
}

/// The production denies (`execute`, `subagent`, `websearch`) with everything else asking: none of the
/// three is offered, and a write still asks and is not written when denied. No websearch call is made,
/// so nothing leaves the machine.
#[tokio::test]
#[ignore = "runs the installed OpenCode with a fake model; run with --ignored"]
async fn the_production_denies_take_the_unproven_tools_out() {
    let (_dir, project, config) = project_with_files();
    let model = start_model(vec![
        Step::Call("write", json!({ "path": "write.txt", "content": "w" })),
        Step::Text("ok"),
    ]);
    let extra =
        json!({ "permission": { "execute": "deny", "subagent": "deny", "websearch": "deny" } });
    let out =
        live_turn_with(&project, &config, &model, &|_| Decision::Deny, open_policy(), &extra).await;
    let offered = offered_tools(&model);
    eprintln!("PRODUCTION offered={offered:?} requests={:?}", out.requests);
    for tool in ["execute", "subagent", "websearch"] {
        assert!(!offered.contains(&tool.to_string()), "{tool} is not offered");
    }
    assert!(!out.requests.is_empty(), "the write asked");
    assert!(!project.join("write.txt").exists(), "the denied write must not happen");
}
