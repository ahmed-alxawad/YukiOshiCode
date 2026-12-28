//! A browser that is lost during a session (here it is killed) is started again by the program on the
//! next request, with the same grants. The call that found it lost is answered, and it is not
//! repeated; an action that may have had an effect is answered as unknown. Runs the real program with
//! a real headless browser and a local test server. The test kills only its own browser, by the
//! process id it finds under its own temporary profile folder.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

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
            .args(["--local-only", "--grant"])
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

    /// Sends the client's question about one effect (`yukioshi/effect`) and returns the whole answer line.
    fn question(&mut self, name: &str, arguments: Value) -> String {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "yukioshi/effect",
            "params": { "name": name, "arguments": arguments },
        });
        writeln!(self.stdin, "{request}").expect("the request is written");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("the answer is read");
        line
    }

    /// Sends one tool call and returns the text of its answer, or the whole line if there is none.
    /// `approved` sets the client's approval, as the client does after the user said yes.
    fn call(&mut self, name: &str, arguments: Value, approved: bool) -> String {
        let mut params = json!({ "name": name, "arguments": arguments });
        if approved {
            params["_meta"] = json!({ "yukioshi/approved": true });
        }
        let request =
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
        writeln!(self.stdin, "{request}").expect("the request is written");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("the answer is read");
        let answer: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
        answer["result"]["content"][0]["text"].as_str().unwrap_or(line.trim()).to_string()
    }
}

/// The main process of each browser started with a profile under `state` (not its helpers).
fn main_browsers(state: &Path) -> Vec<u32> {
    let pattern = format!("user-data-dir={}", state.display());
    let found = Command::new("pgrep").arg("-f").arg(pattern).output().expect("pgrep runs");
    String::from_utf8_lossy(&found.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .map(|bytes| !String::from_utf8_lossy(&bytes).contains("--type="))
                .unwrap_or(false)
        })
        .collect()
}

/// Ends one browser by its process id, and waits until that process is gone.
fn kill_own_browser(pid: u32) {
    let status = Command::new("kill").arg("-9").arg(pid.to_string()).status().expect("kill runs");
    assert!(status.success(), "the test browser {pid} was not killed");
    let started = Instant::now();
    while Path::new(&format!("/proc/{pid}")).exists() && started.elapsed() < Duration::from_secs(10)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn the_only_main_browser(state: &Path) -> u32 {
    let pids = main_browsers(state);
    assert_eq!(pids.len(), 1, "expected one main browser of this test, found {pids:?}");
    pids[0]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_browser_is_started_again_and_the_lost_call_is_not_repeated() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let mut program = Program::start(state.path(), server.port);
    let url = server.url("/");

    let first = program.call("open", json!({ "url": url }), false);
    assert!(first.contains("\"Index\""), "the first call failed: {first}");
    kill_own_browser(the_only_main_browser(state.path()));

    // The call that finds the browser lost is answered, and nothing is repeated.
    let lost = program.call("tabs", json!({}), false);
    assert!(
        lost.contains("the call was not repeated"),
        "the lost call was not answered so: {lost}"
    );
    assert!(
        lost.contains("starts the browser again"),
        "the model was not told of the restart: {lost}"
    );

    // The next request runs on a new browser with the same grant.
    let hits_before = server.hits.load(std::sync::atomic::Ordering::SeqCst);
    let second = program.call("open", json!({ "url": url }), false);
    assert!(second.contains("\"Index\""), "the call after the restart failed: {second}");
    assert!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst) > hits_before,
        "the restarted browser did not reach the granted server"
    );
    assert_eq!(main_browsers(state.path()).len(), 1, "a restarted browser is not running");

    drop(program.stdin);
    let status = program.child.wait().expect("the program ends");
    assert!(status.success(), "the program ended with {status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_that_may_have_had_an_effect_is_not_repeated_and_its_outcome_is_unknown() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let mut program = Program::start(state.path(), server.port);

    let first = program.call("open", json!({ "url": server.url("/") }), false);
    assert!(first.contains("\"Index\""), "the first call failed: {first}");
    // The client asks the question first, while the browser is alive; the user then approves the click.
    let question = program.question("click", json!({ "ref": 1 }));
    assert!(question.contains("\"ask\":true"), "a click must ask: {question}");
    kill_own_browser(the_only_main_browser(state.path()));

    let hits_before = server.hits.load(std::sync::atomic::Ordering::SeqCst);
    let lost = program.call("click", json!({ "ref": 1 }), true);
    assert!(
        lost.contains("had an effect is unknown"),
        "the click was not answered as unknown: {lost}"
    );
    assert!(lost.contains("was not repeated"), "the click was not said to be unrepeated: {lost}");
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst),
        hits_before,
        "the lost action reached the server again"
    );

    drop(program.stdin);
    let status = program.child.wait().expect("the program ends");
    assert!(status.success(), "the program ended with {status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_loss_in_the_same_session_is_also_answered_and_started_again() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let mut program = Program::start(state.path(), server.port);
    let url = server.url("/");

    let first = program.call("open", json!({ "url": url }), false);
    assert!(first.contains("\"Index\""), "the first call failed: {first}");
    let first_pid = the_only_main_browser(state.path());
    kill_own_browser(first_pid);
    let lost = program.call("tabs", json!({}), false);
    assert!(lost.contains("the call was not repeated"), "the first loss was not answered: {lost}");

    // The replacement answers a call, so a later loss is a new loss, not a lost replacement.
    let second = program.call("open", json!({ "url": url }), false);
    assert!(second.contains("\"Index\""), "the call after the first restart failed: {second}");
    let second_pid = the_only_main_browser(state.path());
    assert_ne!(second_pid, first_pid, "the restart did not start a new browser");
    kill_own_browser(second_pid);

    let lost_again = program.call("tabs", json!({}), false);
    assert!(
        lost_again.contains("the call was not repeated"),
        "the second loss was not answered: {lost_again}"
    );
    let hits_before = server.hits.load(std::sync::atomic::Ordering::SeqCst);
    let third = program.call("open", json!({ "url": url }), false);
    assert!(third.contains("\"Index\""), "the call after the second restart failed: {third}");
    assert!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst) > hits_before,
        "the browser after the second restart did not reach the granted server"
    );
    assert_eq!(main_browsers(state.path()).len(), 1, "a third browser is not running");

    drop(program.stdin);
    let status = program.child.wait().expect("the program ends");
    assert!(status.success(), "the program ended with {status}");
}
