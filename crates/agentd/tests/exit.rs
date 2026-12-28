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

/// A backend that is ending removes its socket a moment before it releases the job store. A client
/// that starts the next backend in that moment must get one, not "in use".
#[test]
fn a_start_waits_for_the_ending_backend_to_release_the_store() {
    let work = tempfile::tempdir().expect("temporary folder");
    let data = work.path().join("data");
    fs::create_dir(&data).expect("data folder");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).expect("own folder");
    let ending = yukioshi_agent_store::FileStore::open(&data.join("agents")).expect("store");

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
    std::thread::sleep(Duration::from_millis(700));
    drop(ending);
    let mut stdin = backend.stdin.take().expect("stdin is piped");
    // A backend that gave up has closed the pipe already; its status says so below.
    let _ = writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":0,"method":"hello","params":{{"protocol_version":1}}}}"#
    );
    drop(stdin);

    let started = Instant::now();
    let status = loop {
        if let Some(status) = backend.try_wait().expect("backend status") {
            break status;
        }
        if started.elapsed() > WAIT {
            let _ = backend.kill();
            panic!("the backend is still running after {WAIT:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "exit status: {status}");
}
