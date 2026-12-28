//! The program ends its browser after an idle time, and the next request starts a new one with the
//! same grants. Runs the real program with a real headless browser and a local test server.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use support::TestServer;

struct Program {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Program {
    fn start(state: &Path, port: u16) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_yukioshi-browser"))
            .arg("--state")
            .arg(state)
            .args(["--local-only", "--idle-seconds", "1", "--grant"])
            .arg(format!("127.0.0.1:{port}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the program starts");
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        Self { child, stdin, stdout }
    }

    /// Sends one request and returns the text of its answer, or the whole line if there is none.
    fn call(&mut self, name: &str, arguments: Value) -> String {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        writeln!(self.stdin, "{request}").expect("the request is written");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("the answer is read");
        let answer: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
        answer["result"]["content"][0]["text"].as_str().unwrap_or(line.trim()).to_string()
    }
}

/// Browser processes that were started with a profile under `state`.
fn browsers_of(state: &Path) -> usize {
    let pattern = format!("user-data-dir={}", state.display());
    let found = Command::new("pgrep").arg("-f").arg(pattern).output().expect("pgrep runs");
    String::from_utf8_lossy(&found.stdout).lines().count()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_browser_is_closed_and_the_next_call_starts_a_new_one() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let mut program = Program::start(state.path(), server.port);
    let url = server.url("/");

    let first = program.call("open", json!({ "url": url }));
    assert!(first.contains("\"Index\""), "the first call failed: {first}");
    assert!(browsers_of(state.path()) > 0, "no browser runs after the first call");

    // Idle for longer than the 1 second limit: the browser must end (its stop may take a few seconds).
    let started = std::time::Instant::now();
    while browsers_of(state.path()) > 0 && started.elapsed() < Duration::from_secs(20) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(browsers_of(state.path()), 0, "the idle browser was not closed");

    // The next call starts a new browser, which still has the grant of the start arguments.
    let hits_before = server.hits.load(std::sync::atomic::Ordering::SeqCst);
    let second = program.call("open", json!({ "url": url }));
    assert!(second.contains("\"Index\""), "the call after the idle time failed: {second}");
    assert!(browsers_of(state.path()) > 0, "no browser runs after the next call");
    assert!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst) > hits_before,
        "the new browser did not reach the granted server"
    );

    drop(program.stdin);
    let status = program.child.wait().expect("the program ends");
    assert!(status.success(), "the program ended with {status}");
    assert_eq!(browsers_of(state.path()), 0, "a browser runs after the program ended");
}
