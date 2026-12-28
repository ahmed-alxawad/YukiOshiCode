//! End to end: the real `job-tools` subcommand, started as an agent would start it, talks over a
//! real endpoint to the job tools with a fake engine behind them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use yukioshi_agent_jobtools::guard::{Grant, Limits};
use yukioshi_agent_jobtools::handover::{ENDPOINT_ENV, SECRET_ENV};
use yukioshi_agent_jobtools::tools::{ChildSpec, JobTools, Jobs, View};

#[derive(Default, Clone)]
struct Engine {
    views: Arc<Mutex<HashMap<String, View>>>,
}

#[async_trait]
impl Jobs for Engine {
    async fn start(&self, child: &ChildSpec) -> Result<View, String> {
        let view = View {
            id: child.id.clone(),
            state: "done".into(),
            text: Some("child output".into()),
            agent: child.agent.into(),
        };
        self.views.lock().unwrap().insert(child.id.clone(), view.clone());
        Ok(view)
    }
    async fn send(&self, job: &String, _message: &str) -> Result<(), String> {
        self.view(job).await.map(|_| ())
    }
    async fn wait(&self, jobs: &[String], _timeout: Duration) -> Result<Vec<View>, String> {
        let views = self.views.lock().unwrap();
        Ok(jobs.iter().filter_map(|id| views.get(id).cloned()).collect())
    }
    async fn view(&self, job: &String) -> Result<View, String> {
        self.views.lock().unwrap().get(job).cloned().ok_or_else(|| "unknown job".to_string())
    }
    async fn stop(&self, job: &String) -> Result<(), String> {
        if let Some(view) = self.views.lock().unwrap().get_mut(job) {
            view.state = "stopped".into();
        }
        Ok(())
    }
}

struct Session {
    child: Child,
    lines: BufReader<tokio::process::ChildStdout>,
    next: u64,
}

impl Session {
    async fn spawn(endpoint: &PathBuf, secret: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_yukioshi-agentd"))
            .arg("job-tools")
            .env(SECRET_ENV, secret)
            .env(ENDPOINT_ENV, endpoint)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the job-tools subcommand starts");
        let lines = BufReader::new(child.stdout.take().expect("stdout"));
        Self { child, lines, next: 1 }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let stdin = self.child.stdin.as_mut().expect("stdin");
        stdin.write_all(format!("{line}\n").as_bytes()).await.expect("write");
        let mut reply = String::new();
        tokio::time::timeout(Duration::from_secs(10), self.lines.read_line(&mut reply))
            .await
            .expect("the server answers in time")
            .expect("read");
        serde_json::from_str(&reply).expect("json")
    }

    async fn call(&mut self, name: &str, arguments: Value) -> (bool, String) {
        let reply = self.request("tools/call", json!({"name": name, "arguments": arguments})).await;
        let is_error = reply["result"]["isError"] == json!(true);
        let text = reply["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
        (is_error, text)
    }

    async fn finish(mut self) -> bool {
        drop(self.child.stdin.take());
        let status = tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("the server exits when its input ends")
            .expect("wait");
        status.success()
    }
}

#[tokio::test]
async fn a_child_is_started_read_and_stopped_through_the_real_subcommand() {
    let dir = tempfile::tempdir().expect("folder");
    let endpoint = dir
        .path()
        .join(format!("{}.sock", dir.path().file_name().expect("name").to_string_lossy()));
    let engine = Engine::default();
    let tools = Arc::new(JobTools::new(engine.clone(), Limits::default()));
    let secret = tools
        .register_root(
            "j1".into(),
            Grant {
                policy: Default::default(),
                cwd: PathBuf::from("/work"),
                minutes: 20,
                cost_usd: None,
            },
        )
        .expect("secret");
    let _server = yukioshi_agent_jobtools::gate::open(endpoint.clone(), tools.clone(), "j1".into())
        .await
        .expect("endpoint");

    let mut agent = Session::spawn(&endpoint, &secret).await;
    let listed = agent.request("tools/list", json!({})).await;
    assert_eq!(listed["result"]["tools"].as_array().map(Vec::len), Some(7));

    let (error, text) =
        agent.call("job_start", json!({"agent": "codex", "task": "list files"})).await;
    assert!(!error, "{text}");
    assert!(text.contains("\"id\":\"j2\""), "{text}");
    let (_, listing) = agent.call("job_list", json!({})).await;
    assert!(listing.contains("j2"), "{listing}");
    let (_, read) = agent.call("job_read", json!({"id": "j2"})).await;
    assert!(read.contains("child-result") && read.contains("another agent"), "{read}");
    let (stop_error, stopped) = agent.call("job_stop", json!({"id": "j2"})).await;
    assert!(!stop_error && stopped.contains("\"state\":\"stopped\""), "{stopped}");
    assert_eq!(
        engine.view(&"j2".to_string()).await.map(|v| v.state).ok().as_deref(),
        Some("stopped")
    );

    let (error, handbook) = agent
        .call("handbook", json!({"question": "how do I start claude in the background"}))
        .await;
    assert!(!error && handbook.contains("claude"), "{handbook}");

    tools.end(&"j1".to_string());
    let (error, text) = agent.call("job_list", json!({})).await;
    assert!(error, "the secret ends with the job: {text}");
    assert!(agent.finish().await);
}

#[tokio::test]
async fn a_wrong_secret_gets_only_the_handbook() {
    let dir = tempfile::tempdir().expect("folder");
    let endpoint = dir
        .path()
        .join(format!("{}.sock", dir.path().file_name().expect("name").to_string_lossy()));
    let tools = Arc::new(JobTools::new(Engine::default(), Limits::default()));
    tools
        .register_root(
            "j1".into(),
            Grant {
                policy: Default::default(),
                cwd: PathBuf::from("/work"),
                minutes: 20,
                cost_usd: None,
            },
        )
        .expect("secret");
    let _server = yukioshi_agent_jobtools::gate::open(endpoint.clone(), tools.clone(), "j1".into())
        .await
        .expect("endpoint");

    let mut agent = Session::spawn(&endpoint, "not-the-secret").await;
    let listed = agent.request("tools/list", json!({})).await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, ["handbook"]);
    let (error, text) = agent.call("job_start", json!({"agent": "codex", "task": "x"})).await;
    assert!(error && text.contains("not available"), "{text}");
    assert!(agent.finish().await);
}
