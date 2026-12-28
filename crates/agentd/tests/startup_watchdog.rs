//! A start that hangs exits by itself with one line and a non-zero code, and the next start works.
//! Needs the `start-hang-test` feature: a release build has no hang hook.
#![cfg(feature = "start-hang-test")]

use std::{
    fs,
    io::{Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(60);

fn backend(data: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_yukioshi-agentd"));
    command.arg("--data-dir").arg(data).arg("--stdio").env("PATH", data);
    command
}

#[test]
fn a_hung_start_exits_with_a_line_and_the_next_start_works() {
    let work = tempfile::tempdir().expect("temporary folder");
    let data = work.path().join("data");
    fs::create_dir(&data).expect("data folder");

    let mut hung = backend(&data)
        .env("YUKIOSHI_AGENTD_TEST_HANG_START", "1")
        .env("YUKIOSHI_AGENTD_TEST_START_LIMIT_MS", "500")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("backend starts");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = hung.try_wait().expect("backend status") {
            break status;
        }
        if started.elapsed() > WAIT {
            let _ = hung.kill();
            panic!("the hung start is still running after {WAIT:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    hung.stderr.take().expect("stderr").read_to_string(&mut stderr).expect("stderr is read");
    assert_eq!(status.code(), Some(75), "exit code of a hung start: {status}");
    assert!(stderr.contains("not ready to serve"), "{stderr}");

    // The store lock of the hung start went with its process: a start without the hang gets ready.
    let mut next =
        backend(&data).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().expect("starts");
    let mut stdin = next.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":0,"method":"hello","params":{{"protocol_version":1}}}}"#
    )
    .expect("hello is sent");
    drop(stdin);
    let status = next.wait().expect("backend ends");
    assert!(status.success(), "the next start failed: {status}");
}
