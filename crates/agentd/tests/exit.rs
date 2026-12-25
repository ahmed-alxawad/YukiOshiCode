#![cfg(unix)]
//! The backend ends when its client has left.

use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(20);

#[test]
fn a_stdio_client_that_leaves_right_after_hello_ends_the_backend() {
    let work = tempfile::tempdir().expect("temporary folder");
    let data = work.path().join("data");
    fs::create_dir(&data).expect("data folder");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).expect("own folder");

    let mut backend = Command::new(env!("CARGO_BIN_EXE_yukioshi-agentd"))
        .arg("--data-dir")
        .arg(&data)
        .arg("--stdio")
        .env("PATH", work.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("backend starts");
    let mut stdin = backend.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":0,"method":"hello","params":{{"protocol_version":1}}}}"#
    )
    .expect("hello is sent");
    drop(stdin);

    let started = Instant::now();
    loop {
        if let Some(status) = backend.try_wait().expect("backend status") {
            assert!(status.success(), "the backend failed: {status}");
            return;
        }
        if started.elapsed() > WAIT {
            let _ = backend.kill();
            panic!("the backend still runs {WAIT:?} after its only client left");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
