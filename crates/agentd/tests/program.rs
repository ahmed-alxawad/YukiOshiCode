//! The finished program, over its socket. It runs with an empty home and a PATH without agents, so
//! that no real agent of the user is ever found or started.
#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(10);
const PROGRAM: &str = env!("CARGO_BIN_EXE_yukioshi-agentd");

/// Ends the program when a test fails.
struct Backend(Child);

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Backend {
    fn start(data: &Path) -> Self {
        let child = Command::new(PROGRAM)
            .arg("--data-dir")
            .arg(data)
            .env_clear()
            .env("HOME", data)
            .env("PATH", data)
            .env("ANTHROPIC_API_KEY", "made-up")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn ended(&mut self) -> bool {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.success();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

struct Client {
    reader: BufReader<UnixStream>,
    calls: u64,
}

impl Client {
    fn connect(data: &Path) -> Self {
        let socket = data.join("agents/agentd.sock");
        let deadline = Instant::now() + PATIENCE;
        let stream = loop {
            match UnixStream::connect(&socket) {
                Ok(stream) => break stream,
                Err(error) => assert!(Instant::now() < deadline, "no socket: {error}"),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut client = Self { reader: BufReader::new(stream), calls: 0 };
        client.call("hello", json!({"protocol_version": 1}));
        client
    }

    fn line(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// Reads terminal output until it holds `wanted`.
    fn output_until(&mut self, seen: &mut String, wanted: &str) {
        while !seen.contains(wanted) {
            let line = self.line();
            if let Some(data) = line["params"]["value"]["data"].as_str() {
                let bytes = STANDARD.decode(data).unwrap();
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.calls += 1;
        let call = json!({"jsonrpc": "2.0", "id": self.calls, "method": method, "params": params});
        writeln!(self.reader.get_mut(), "{call}").unwrap();
        // Events of an attachment may come in between.
        loop {
            let line = self.line();
            if line["id"] == self.calls {
                return line;
            }
        }
    }
}

#[test]
fn the_version_is_all_it_prints() {
    let output = Command::new(PROGRAM).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn it_answers_refuses_a_second_copy_and_ends_when_asked_to_finish() {
    let data = tempfile::tempdir().unwrap();
    let mut backend = Backend::start(data.path());
    let mut client = Client::connect(data.path());
    assert_eq!(client.call("job.list", json!({}))["result"], json!([]));

    let mut second = Backend::start(data.path());
    assert!(!second.ended(), "a second backend must not run beside the first");

    client.call("server.finish", json!({}));
    assert!(backend.ended());
}

#[test]
fn a_signal_ends_it_cleanly() {
    let data = tempfile::tempdir().unwrap();
    let mut backend = Backend::start(data.path());
    Client::connect(data.path());
    let id = backend.0.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &id]).status().unwrap().success());
    assert!(backend.ended());
    assert!(!data.path().join("agents/agentd.sock").exists());
}

#[test]
fn a_terminal_is_held_by_the_program_itself_and_outlives_it() {
    use std::os::unix::fs::PermissionsExt;

    let data = tempfile::tempdir().unwrap();
    // Stands in for the agent's own interface. Only shell builtins: the PATH has nothing else.
    let fake = data.path().join("claude");
    let script = "#!/bin/sh\necho key=${ANTHROPIC_API_KEY-none} mark=${YUKIOSHI_AGENT_CHILD:+set}\n\
                  while read line; do echo got $line; done\n";
    let script = script.replace("YUKIOSHI_AGENT_CHILD", yukioshi_agent_protocol::AGENT_MARK_ENV);
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut backend = Backend::start(data.path());
    let mut client = Client::connect(data.path());
    let open = json!({"agent": "claude", "cwd": data.path(), "cols": 80, "rows": 24});
    let opened = client.call("terminal.open", open);
    let id = opened["result"]["id"].as_str().unwrap_or_else(|| panic!("{opened}")).to_owned();
    let attach = json!({"terminal": id, "cols": 80, "rows": 24});
    client.call("terminal.attach", attach.clone());
    client.output_until(&mut String::new(), "key=none mark=set");

    client.call("server.finish", json!({}));
    drop(client);
    assert!(backend.ended());

    let _next = Backend::start(data.path());
    let mut client = Client::connect(data.path());
    client.call("terminal.attach", attach);
    let typed = STANDARD.encode("hi\n");
    client.call("terminal.input", json!({"terminal": id, "data": typed}));
    client.output_until(&mut String::new(), "got hi");
    assert!(client.call("terminal.close", json!({"terminal": id}))["error"].is_null());
}
