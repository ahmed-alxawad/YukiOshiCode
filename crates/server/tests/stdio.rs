//! The built binary: the ready line, exit on stdin close, the service file option and the password rules.
//! The child is killed by a guard if a test fails, and the service file lives in a temporary folder.
mod common;

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{fake_upstream, free_port};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_yukioshi-server")
}

fn spawn(args: &[String], password: Option<&str>) -> Child {
    let mut command = Command::new(binary());
    command
        .args(args)
        .env_remove("YUKIOSHI_PASSWORD")
        .env_remove("YUKIOSHI_SERVER_PASSWORD")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(password) = password {
        command.env("YUKIOSHI_PASSWORD", password);
    }
    command.spawn().expect("spawn the binary")
}

fn args_for(upstream_port: u16, port: u16, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "--stdio".to_owned(),
        "--upstream".to_owned(),
        format!("http://127.0.0.1:{upstream_port}"),
        "--port".to_owned(),
        port.to_string(),
    ];
    args.extend(extra.iter().map(|value| (*value).to_owned()));
    args
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ready_line_is_one_json_object_and_stdin_close_stops_it() {
    let upstream = fake_upstream().await;
    let port = free_port().await;
    let mut child =
        ChildGuard(spawn(&args_for(upstream.port, port, &[]), Some("stdio-test-password")));
    let stdout = child.0.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout);
    let mut ready = String::new();
    lines.read_line(&mut ready).expect("ready line");
    assert_eq!(ready, format!("{{\"url\":\"http://127.0.0.1:{port}\"}}\n"));
    let started = Instant::now();
    drop(child.0.stdin.take());
    // The child closes stdout when it exits, so reading to the end shows nothing else was printed.
    let mut rest = String::new();
    let _ = lines.read_to_string(&mut rest);
    assert_eq!(rest, "", "nothing else goes to stdout");
    let status = wait_with_timeout(&mut child.0, Duration::from_secs(10)).expect("exits");
    assert!(status.success(), "exits cleanly when stdin closes");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_password_must_come_from_the_environment() {
    let upstream = fake_upstream().await;
    let port = free_port().await;
    let mut child = ChildGuard(spawn(&args_for(upstream.port, port, &[]), None));
    drop(child.0.stdin.take());
    let status = wait_with_timeout(&mut child.0, Duration::from_secs(10)).expect("exits");
    assert!(!status.success(), "no password means no server");
    let mut stderr = String::new();
    child.0.stderr.take().map(|mut err| err.read_to_string(&mut stderr));
    assert!(stderr.contains("password"), "the error names the missing password: {stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_password_on_the_command_line_is_refused() {
    let output = Command::new(binary())
        .args(["--upstream", "http://127.0.0.1:9", "--password", "from-the-command-line"])
        .env_remove("YUKIOSHI_PASSWORD")
        .output()
        .expect("run");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("from-the-command-line"), "the value is not echoed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_service_file_option_writes_and_removes_the_registration() {
    let upstream = fake_upstream().await;
    let port = free_port().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("service.json");
    let args = args_for(upstream.port, port, &["--service", file.to_str().unwrap_or("")]);
    let mut child = ChildGuard(spawn(&args, Some("service-test-password")));
    let stdout = child.0.stdout.take().expect("stdout");
    let mut ready = String::new();
    BufReader::new(stdout).read_line(&mut ready).expect("ready");
    let record =
        yukioshi_server::service_file::read(&file).expect("registration exists while running");
    assert_eq!(record.url, format!("http://127.0.0.1:{port}"));
    assert_eq!(record.password, "service-test-password");
    assert_eq!(record.pid, child.0.id());
    drop(child.0.stdin.take());
    let status = wait_with_timeout(&mut child.0, Duration::from_secs(10)).expect("exits");
    assert!(status.success());
    assert!(!file.exists(), "the registration is removed on shutdown");
}

fn wait_with_timeout(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
