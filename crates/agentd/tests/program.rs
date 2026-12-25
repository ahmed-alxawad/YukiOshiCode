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

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.calls += 1;
        let call = json!({"jsonrpc": "2.0", "id": self.calls, "method": method, "params": params});
        writeln!(self.reader.get_mut(), "{call}").unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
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
