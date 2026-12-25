//! A fake `codex app-server` that replays recorded sessions, one script per process it is asked to start.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex},
    sync::{mpsc, watch},
};
use yukioshi_agent_protocol::{AgentError, ChildControl, ChildIo, ExitInfo, ProcessSpec, Spawner};

/// How long the fake waits for the client before it calls the test a failure.
const CLIENT_PATIENCE: Duration = Duration::from_secs(10);

/// One step of a script.
#[derive(Debug, Clone)]
pub enum Step {
    /// The client must send a message with this method.
    Expect(String),
    /// The client must answer the open server request with exactly this result.
    ExpectAnswer(Value),
    /// The server sends a message with a method.
    Notify(Value),
    /// The server sends a request. It stays open until the client answers.
    Ask(Value),
    /// The server sends an answer to the request the client just sent.
    Answer(Value),
    /// The server sends these bytes as they are.
    Raw(Vec<u8>),
    /// The server stops printing and ends. The process exits when the client closes its input.
    Finish(i32),
    /// The server ends at once, as if it crashed.
    Crash(i32),
}

/// Reads a recorded fixture: one JSON object per line, with `dir` "in", "out" or "exit".
pub fn script_from_fixture(text: &str) -> Vec<Step> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let entry: Value = serde_json::from_str(line).unwrap_or(Value::Null);
            let msg = entry.get("msg").cloned().unwrap_or(Value::Null);
            match entry.get("dir").and_then(Value::as_str) {
                Some("exit") => {
                    Step::Finish(entry.get("code").and_then(Value::as_i64).unwrap_or(0) as i32)
                }
                Some("in") if msg.get("method").is_some() => {
                    Step::Expect(msg["method"].as_str().unwrap_or_default().into())
                }
                Some("in") => Step::ExpectAnswer(msg.get("result").cloned().unwrap_or(Value::Null)),
                _ if msg.get("method").is_some() && msg.get("id").is_some() => Step::Ask(msg),
                _ if msg.get("method").is_some() => Step::Notify(msg),
                _ => Step::Answer(msg),
            }
        })
        .collect()
}

pub fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("cannot read {path}: {error}"))
}

/// Everything the client sent, and every problem the fake found, across all processes it started.
#[derive(Default)]
pub struct Log {
    pub client_messages: Mutex<Vec<Value>>,
    pub problems: Mutex<Vec<String>>,
    pub spawns: Mutex<Vec<ProcessSpec>>,
}

impl Log {
    pub fn spawns_count(&self) -> usize {
        lock(&self.spawns).len()
    }
}

pub struct FakeSpawner {
    scripts: Mutex<VecDeque<Vec<Step>>>,
    pub log: Arc<Log>,
}

impl FakeSpawner {
    /// The first process replays the first script, the second process the second, and so on.
    pub fn new(scripts: Vec<Vec<Step>>) -> Arc<Self> {
        Arc::new(Self { scripts: Mutex::new(scripts.into()), log: Arc::new(Log::default()) })
    }
}

#[async_trait]
impl Spawner for FakeSpawner {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        lock(&self.log.spawns).push(spec.clone());
        if spec.args.iter().any(|arg| arg == "--version") {
            return Ok(version_process());
        }
        let script = lock(&self.scripts).pop_front();
        let Some(script) = script else {
            return Err(AgentError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no script left",
            )));
        };
        let (client_in, fake_in) = duplex(1 << 16);
        let (fake_out, client_out) = duplex(1 << 16);
        let (exit_tx, exit_rx) = watch::channel(None);
        let (kill_tx, kill_rx) = mpsc::channel(1);
        tokio::spawn(run(script, fake_in, fake_out, self.log.clone(), exit_tx, kill_rx));
        Ok(ChildIo {
            stdin: Box::new(client_in),
            stdout: Box::new(client_out),
            control: Arc::new(FakeChild { exit: exit_rx, kill: kill_tx }),
        })
    }
}

fn version_process() -> ChildIo {
    let (mut writer, reader) = duplex(256);
    tokio::spawn(async move {
        let _ = writer.write_all(b"codex-cli 0.179.0\n").await;
    });
    let (stdin, _) = duplex(256);
    let (exit_tx, exit_rx) = watch::channel(Some(ExitInfo { code: Some(0), signal: None }));
    let (kill_tx, _) = mpsc::channel(1);
    drop(exit_tx);
    ChildIo {
        stdin: Box::new(stdin),
        stdout: Box::new(reader),
        control: Arc::new(FakeChild { exit: exit_rx, kill: kill_tx }),
    }
}

struct FakeChild {
    exit: watch::Receiver<Option<ExitInfo>>,
    kill: mpsc::Sender<()>,
}

#[async_trait]
impl ChildControl for FakeChild {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn stderr_tail(&self) -> String {
        String::new()
    }

    async fn wait(&self) -> ExitInfo {
        let mut exit = self.exit.clone();
        match exit.wait_for(Option::is_some).await {
            Ok(info) => info.clone().unwrap_or_default(),
            Err(_) => ExitInfo::default(),
        }
    }

    async fn stop(&self, _grace: Duration) -> ExitInfo {
        let _ = self.kill.send(()).await;
        self.wait().await
    }
}

async fn run(
    script: Vec<Step>,
    input: tokio::io::DuplexStream,
    mut output: tokio::io::DuplexStream,
    log: Arc<Log>,
    exit: watch::Sender<Option<ExitInfo>>,
    mut kill: mpsc::Receiver<()>,
) {
    let mut input = BufReader::new(input);
    let mut last_request = Value::Null;
    let mut open_request = Value::Null;
    let code = tokio::select! {
        code = play(&script, &mut input, &mut output, &log, &mut last_request, &mut open_request) => code,
        _ = kill.recv() => 0,
    };
    let _ = exit.send(Some(ExitInfo { code: Some(code), signal: None }));
}

/// Plays the script. Returns the exit code when the script is over and the client has closed its input.
async fn play(
    script: &[Step],
    input: &mut BufReader<tokio::io::DuplexStream>,
    output: &mut tokio::io::DuplexStream,
    log: &Log,
    last_request: &mut Value,
    open_request: &mut Value,
) -> i32 {
    for step in script {
        match step {
            Step::Expect(method) => {
                let Some(msg) = read_client(input, log).await else { return 1 };
                if msg.get("method").and_then(Value::as_str) != Some(method) {
                    problem(log, format!("expected {method}, client sent {msg}"));
                    return 1;
                }
                *last_request = msg.get("id").cloned().unwrap_or(Value::Null);
            }
            Step::ExpectAnswer(result) => {
                let Some(msg) = read_client(input, log).await else { return 1 };
                if msg.get("id") != Some(open_request) || msg.get("result") != Some(result) {
                    problem(
                        log,
                        format!("expected an answer {result} to {open_request}, client sent {msg}"),
                    );
                    return 1;
                }
            }
            Step::Notify(msg) => write(output, msg).await,
            Step::Ask(msg) => {
                *open_request = msg.get("id").cloned().unwrap_or(Value::Null);
                write(output, msg).await;
            }
            Step::Answer(template) => {
                let mut msg = template.clone();
                if let Some(object) = msg.as_object_mut() {
                    object.insert("id".into(), last_request.clone());
                }
                write(output, &msg).await;
            }
            Step::Raw(bytes) => {
                let _ = output.write_all(bytes).await;
                let _ = output.flush().await;
            }
            Step::Finish(_) => break,
            Step::Crash(code) => return *code,
        }
    }
    let code = match script.last() {
        Some(Step::Finish(code)) => *code,
        _ => 0,
    };
    // Like the real server, stay up until the client closes its input.
    loop {
        let mut line = String::new();
        match tokio::time::timeout(CLIENT_PATIENCE, input.read_line(&mut line)).await {
            Ok(Ok(0)) | Ok(Err(_)) => return code,
            Ok(Ok(_)) => {
                if let Ok(msg) = serde_json::from_str::<Value>(line.trim()) {
                    lock(&log.client_messages).push(msg);
                }
            }
            Err(_) => return code,
        }
    }
}

async fn read_client(input: &mut BufReader<tokio::io::DuplexStream>, log: &Log) -> Option<Value> {
    let mut line = String::new();
    match tokio::time::timeout(CLIENT_PATIENCE, input.read_line(&mut line)).await {
        Ok(Ok(n)) if n > 0 => {
            let msg: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
            lock(&log.client_messages).push(msg.clone());
            Some(msg)
        }
        _ => {
            problem(log, "the client did not send the expected message".into());
            None
        }
    }
}

async fn write(output: &mut tokio::io::DuplexStream, msg: &Value) {
    let mut text = msg.to_string();
    text.push('\n');
    let _ = output.write_all(text.as_bytes()).await;
    let _ = output.flush().await;
}

fn problem(log: &Log, text: String) {
    lock(&log.problems).push(text);
}

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The text the fake received from the client, for assertions about the requests.
pub fn client_requests(log: &Log, method: &str) -> Vec<Value> {
    lock(&log.client_messages)
        .iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some(method))
        .cloned()
        .collect()
}

pub fn raw_line(text: &str) -> Step {
    Step::Raw(format!("{text}\n").into_bytes())
}
