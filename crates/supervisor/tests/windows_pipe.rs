//! The extra pipe on Windows: the child gets two inherited handles, reads one and writes the
//! other. The test starts this test binary again as the child (`pipe_child_helper`). NOT RUN YET:
//! written on a machine without Windows; run it on Windows with
//! `cargo test -p yukioshi-agent-supervisor --test windows_pipe`.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use yukioshi_agent_protocol::ProcessSpec;
use yukioshi_agent_supervisor::{PIPE_READ_PLACEHOLDER, PIPE_WRITE_PLACEHOLDER, Supervisor};

const HELPER_ENV: &str = "YUKIOSHI_PIPE_HELPER";

/// The child side. It does work only when the test below started it (the variable is set);
/// otherwise it passes at once.
#[test]
fn pipe_child_helper() {
    if std::env::var_os(HELPER_ENV).is_none() {
        return;
    }
    let read = handle_from_env("YUKIOSHI_PIPE_READ");
    let write = handle_from_env("YUKIOSHI_PIPE_WRITE");
    // SAFETY: the supervisor passed these inherited handles to this process, and nothing else
    // in the process owns them; the files close them when they are dropped.
    let mut input = unsafe { std::fs::File::from_raw_handle(read as RawHandle) };
    let mut answers = unsafe { std::fs::File::from_raw_handle(write as RawHandle) };
    let mut line = [0u8; 5];
    input.read_exact(&mut line).unwrap();
    assert_eq!(&line, b"ping\n");
    answers.write_all(b"pong\n").unwrap();
}

fn handle_from_env(name: &str) -> usize {
    std::env::var(name).unwrap().parse().unwrap()
}

#[tokio::test]
async fn a_child_reads_one_handle_and_writes_the_other() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf()).unwrap();
    let spec = ProcessSpec {
        program: std::env::current_exe().unwrap(),
        args: vec!["--exact".into(), "pipe_child_helper".into(), "--nocapture".into()],
        cwd: work.path().to_path_buf(),
        env_set: BTreeMap::from([
            (HELPER_ENV.to_owned(), "1".to_owned()),
            ("YUKIOSHI_PIPE_READ".to_owned(), PIPE_READ_PLACEHOLDER.to_owned()),
            ("YUKIOSHI_PIPE_WRITE".to_owned(), PIPE_WRITE_PLACEHOLDER.to_owned()),
        ]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let (child, pipe) = supervisor.spawn_with_pipe(spec).await.unwrap();
    let yukioshi_agent_supervisor::ChildPipe { mut to_child, mut from_child } = pipe;

    to_child.write_all(b"ping\n").await.unwrap();
    let mut answer = [0u8; 5];
    tokio::time::timeout(Duration::from_secs(20), from_child.read_exact(&mut answer))
        .await
        .expect("the child answers within 20 s")
        .unwrap();
    assert_eq!(&answer, b"pong\n");

    let info = tokio::time::timeout(Duration::from_secs(20), child.control.wait())
        .await
        .expect("the child ends after its answer");
    assert_eq!(info.code, Some(0));
}
