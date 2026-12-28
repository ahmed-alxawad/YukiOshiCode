//! A fake ACP agent. It replays a recorded session from `fixtures/` and checks every message the
//! backend sends against the recording. A message out of order, or with another method, fails the
//! test. Scripts can add garbage, a sudden end, or an answer that never comes.

use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};
use yukioshi_agent_protocol::{AgentError, ChildControl, ChildIo, ExitInfo, ProcessSpec, Spawner};

const PIPE: usize = 1 << 16;

/// One step of a script.
#[derive(Clone, Debug)]
pub enum Step {
    /// The backend must send this next. Results are compared only when `strict` is set, since
    /// some recorded answers depend on what the backend does not offer.
    Expect { msg: Value, strict: bool },
    /// The agent sends this message.
    Emit(Value),
    /// The agent sends these bytes as they are.
    Raw(String),
    /// The agent ends: its output closes.
    Close,
}

/// One line of a recording: a marker, or a message with its direction.
pub enum Record {
    Mark(String),
    Message { dir: String, msg: Value },
}

/// The folder the recording ran in. The fixture writes it as `/work`; a replay puts its own
/// folder there, so that paths the agent names are inside the session's working folder.
pub const RECORDED_ROOT: &str = "/work";

pub fn load(path: &Path, root: &str) -> Vec<Record> {
    let text = std::fs::read_to_string(path).expect("read fixture");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).expect("fixture line is JSON");
            relocate(&mut value, root);
            match value.get("mark").and_then(Value::as_str) {
                Some(mark) => Record::Mark(mark.to_string()),
                None => Record::Message {
                    dir: value["dir"].as_str().expect("dir").to_string(),
                    msg: value["msg"].clone(),
                },
            }
        })
        .collect()
}

/// The steps between two markers. `to` may be `"end"`.
pub fn steps(records: &[Record], from: &str, to: &str) -> Vec<Step> {
    let start = marker(records, from).map_or(0, |index| index + 1);
    let end = marker(records, to).unwrap_or(records.len());
    records[start..end]
        .iter()
        .filter_map(|record| match record {
            Record::Mark(_) => None,
            Record::Message { dir, msg } if dir == "in" => {
                let is_response = msg.get("method").is_none();
                let null_result = msg.get("result") == Some(&Value::Null);
                Some(Step::Expect { msg: msg.clone(), strict: !(is_response && null_result) })
            }
            Record::Message { msg, .. } => Some(Step::Emit(msg.clone())),
        })
        .collect()
}

fn marker(records: &[Record], name: &str) -> Option<usize> {
    records.iter().position(|record| matches!(record, Record::Mark(mark) if mark == name))
}

/// The session id the recording used, from its `session/load` request.
pub fn recorded_session_id(records: &[Record]) -> String {
    records
        .iter()
        .find_map(|record| match record {
            Record::Message { dir, msg } if dir == "in" && msg["method"] == "session/load" => {
                msg["params"]["sessionId"].as_str().map(str::to_string)
            }
            _ => None,
        })
        .expect("the recording has a session/load")
}

fn relocate(value: &mut Value, root: &str) {
    match value {
        Value::String(text) if text.contains(RECORDED_ROOT) => {
            *text = text.replace(RECORDED_ROOT, root)
        }
        Value::Array(items) => items.iter_mut().for_each(|item| relocate(item, root)),
        Value::Object(map) => map.values_mut().for_each(|item| relocate(item, root)),
        _ => {}
    }
}

/// The index of the first step that carries `method`, sent by either side.
pub fn position_of(steps: &[Step], method: &str) -> usize {
    steps
        .iter()
        .position(|step| match step {
            Step::Expect { msg, .. } | Step::Emit(msg) => msg["method"] == method,
            _ => false,
        })
        .expect("the script has that method")
}

/// Starts scripted processes in order. `--version` and `usage` are answered without a script.
pub struct FakeSpawner {
    processes: Mutex<VecDeque<Vec<Step>>>,
    usage_text: Option<String>,
    problems: Arc<Mutex<Vec<String>>>,
    arguments: Mutex<Vec<Vec<std::ffi::OsString>>>,
}

impl FakeSpawner {
    pub fn new(processes: Vec<Vec<Step>>, usage_text: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            processes: Mutex::new(processes.into()),
            usage_text,
            problems: Arc::new(Mutex::new(Vec::new())),
            arguments: Mutex::new(Vec::new()),
        })
    }

    /// The command-line arguments of every process started, in order.
    pub fn arguments(&self) -> Vec<Vec<std::ffi::OsString>> {
        self.arguments.lock().expect("arguments").clone()
    }

    /// Everything the backend did that the script did not allow.
    pub fn problems(&self) -> Vec<String> {
        self.problems.lock().expect("problems").clone()
    }

    pub fn scripts_left(&self) -> usize {
        self.processes.lock().expect("processes").len()
    }
}

#[async_trait]
impl Spawner for FakeSpawner {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        self.arguments.lock().expect("arguments").push(spec.args.clone());
        match spec.args.first().and_then(|arg| arg.to_str()) {
            Some("--version") => Ok(canned("fake-agent 1.0.0\n")),
            Some("usage") => match &self.usage_text {
                Some(text) => Ok(canned(text)),
                None => Err(AgentError::Exited("the fake agent has no usage".into())),
            },
            _ => {
                let script =
                    self.processes.lock().expect("processes").pop_front().ok_or_else(|| {
                        AgentError::NotInstalled("no scripted process is left".into())
                    })?;
                Ok(scripted(script, self.problems.clone()))
            }
        }
    }
}

struct FakeControl {
    code: Option<i32>,
}

#[async_trait]
impl ChildControl for FakeControl {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn stderr_tail(&self) -> String {
        String::new()
    }

    async fn wait(&self) -> ExitInfo {
        ExitInfo { code: self.code, signal: None }
    }

    async fn stop(&self, _grace: std::time::Duration) -> ExitInfo {
        ExitInfo { code: self.code, signal: None }
    }
}

/// A process that prints `text`, then ends with code 0.
fn canned(text: &str) -> ChildIo {
    let (mut agent_side, client_side) = duplex(PIPE);
    let text = text.to_string();
    tokio::spawn(async move {
        let _ = agent_side.write_all(text.as_bytes()).await;
    });
    ChildIo {
        stdin: Box::new(tokio::io::sink()),
        stdout: Box::new(client_side),
        control: Arc::new(FakeControl { code: Some(0) }),
    }
}

fn scripted(steps: Vec<Step>, problems: Arc<Mutex<Vec<String>>>) -> ChildIo {
    let (client_stdin, agent_in) = duplex(PIPE);
    let (agent_out, client_stdout) = duplex(PIPE);
    tokio::spawn(run(steps, agent_in, agent_out, problems));
    ChildIo {
        stdin: Box::new(client_stdin),
        stdout: Box::new(client_stdout),
        control: Arc::new(FakeControl { code: Some(0) }),
    }
}

async fn run(
    steps: Vec<Step>,
    agent_in: DuplexStream,
    mut agent_out: DuplexStream,
    problems: Arc<Mutex<Vec<String>>>,
) {
    let mut reader = BufReader::new(agent_in);
    let mut ids: HashMap<String, Value> = HashMap::new();
    for step in steps {
        match step {
            Step::Emit(mut msg) => {
                remap_response_id(&mut msg, &ids);
                if write_line(&mut agent_out, &msg.to_string()).await.is_err() {
                    return;
                }
            }
            Step::Raw(text) => {
                if write_line(&mut agent_out, &text).await.is_err() {
                    return;
                }
            }
            Step::Close => return,
            Step::Expect { msg, strict } => {
                let Some(line) = read_line(&mut reader).await else {
                    problems
                        .lock()
                        .expect("problems")
                        .push(format!("the backend ended, the script expected {}", msg["method"]));
                    return;
                };
                let actual: Value =
                    serde_json::from_str(&line).unwrap_or_else(|_| json!({ "unparsable": line }));
                if let Err(reason) = check(&msg, &actual, strict, &mut ids) {
                    problems.lock().expect("problems").push(reason);
                    return;
                }
            }
        }
    }
    // The script is done. Anything more from the backend is a problem, until it closes its input.
    while let Some(line) = read_line(&mut reader).await {
        problems
            .lock()
            .expect("problems")
            .push(format!("unexpected message from the backend: {}", clip(&line)));
    }
}

async fn read_line(reader: &mut BufReader<DuplexStream>) -> Option<String> {
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await.ok()?;
        if read == 0 {
            return None;
        }
        if !line.trim().is_empty() {
            return Some(line.trim_end().to_string());
        }
    }
}

async fn write_line(out: &mut DuplexStream, text: &str) -> std::io::Result<()> {
    out.write_all(text.as_bytes()).await?;
    out.write_all(b"\n").await?;
    out.flush().await
}

/// Ids of the backend's requests differ between runs. The script answers with the id the backend
/// actually used, so it has to know which recorded id stands for which real one.
fn remap_response_id(msg: &mut Value, ids: &HashMap<String, Value>) {
    if msg.get("method").is_some() {
        return;
    }
    let Some(recorded) = msg.get("id") else {
        return;
    };
    if let Some(actual) = ids.get(&recorded.to_string()) {
        msg["id"] = actual.clone();
    }
}

fn check(
    expected: &Value,
    actual: &Value,
    strict: bool,
    ids: &mut HashMap<String, Value>,
) -> Result<(), String> {
    if let Some(method) = expected.get("method").and_then(Value::as_str) {
        if actual.get("method").and_then(Value::as_str) != Some(method) {
            return Err(format!(
                "expected {method}, the backend sent {}",
                clip(&actual.to_string())
            ));
        }
        if expected.pointer("/params/sessionId") != actual.pointer("/params/sessionId")
            && expected.pointer("/params/sessionId").is_some()
        {
            return Err(format!("{method} is for another session"));
        }
        if let Some(id) = expected.get("id") {
            ids.insert(id.to_string(), actual.get("id").cloned().unwrap_or(Value::Null));
        }
        return Ok(());
    }
    if actual.get("method").is_some() || actual.get("id") != expected.get("id") {
        return Err(format!(
            "expected an answer to {}, the backend sent {}",
            expected["id"],
            clip(&actual.to_string())
        ));
    }
    if expected.get("error").is_some() {
        return if actual.get("error").is_some() {
            Ok(())
        } else {
            Err("expected an error answer".into())
        };
    }
    if strict && expected.get("result") != actual.get("result") {
        return Err(format!(
            "the answer to {} differs: {}",
            expected["id"],
            clip(&actual.to_string())
        ));
    }
    Ok(())
}

fn clip(text: &str) -> String {
    text.chars().take(160).collect()
}
