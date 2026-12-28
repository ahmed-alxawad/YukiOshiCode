//! The real backend program, started and driven over its socket. Shared by the program test and
//! the end-to-end test of the job tools. Every test gets its own folders.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub const PATIENCE: Duration = Duration::from_secs(10);
pub const PROGRAM: &str = env!("CARGO_BIN_EXE_yukioshi-agentd");

/// Ends the program when a test fails.
pub struct Backend(pub Child);

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The arguments that start the backend without the agent sandbox. The tests here check the job
/// tools and the program, not the sandbox, and the sandbox has its own tests.
pub const NO_SANDBOX: &[&str] = &["--agent-sandbox", "off"];

impl Backend {
    pub fn start(data: &Path) -> Self {
        Self::start_with(data, &[])
    }

    /// Starts the backend with more arguments after its data folder.
    pub fn start_with(data: &Path, extra: &[&str]) -> Self {
        let child = Command::new(PROGRAM)
            .arg("--data-dir")
            .arg(data)
            .args(extra)
            .env_clear()
            .env("HOME", data)
            .env("PATH", data)
            .env("ANTHROPIC_API_KEY", "made-up")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    pub fn ended(&mut self) -> bool {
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

pub struct Client {
    reader: BufReader<UnixStream>,
    calls: u64,
}

impl Client {
    pub fn connect(data: &Path) -> Self {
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

    pub fn line(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// Reads terminal output until it holds `wanted`.
    pub fn output_until(&mut self, seen: &mut String, wanted: &str) {
        while !seen.contains(wanted) {
            let line = self.line();
            if let Some(data) = line["params"]["value"]["data"].as_str() {
                let bytes = STANDARD.decode(data).unwrap();
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Value {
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
