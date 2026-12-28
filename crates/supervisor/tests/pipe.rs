//! The extra pipe of a child: the child reads what the backend writes on fd 3 and
//! answers on fd 4. The pipe ends when the child ends, and only then.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use yukioshi_agent_protocol::{AgentError, ProcessSpec};
use yukioshi_agent_supervisor::{ChildPipe, Supervisor};

fn sh(script: &str, cwd: &Path) -> ProcessSpec {
    ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: cwd.to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

#[tokio::test]
async fn a_child_reads_fd_3_and_answers_on_fd_4() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf()).unwrap();
    let (child, pipe) =
        supervisor.spawn_with_pipe(sh("exec cat <&3 >&4", work.path())).await.unwrap();
    let ChildPipe { mut to_child, from_child } = pipe;
    let mut answers = BufReader::new(from_child);

    to_child.write_all(b"ping\n").await.unwrap();
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(10), answers.read_line(&mut line))
        .await
        .expect("the child answers within 10 s")
        .unwrap();
    assert_eq!(line, "ping\n");

    drop(to_child);
    let info = tokio::time::timeout(Duration::from_secs(10), child.control.wait())
        .await
        .expect("the child ends when its input ends");
    assert_eq!(info.code, Some(0));
}

#[tokio::test]
async fn the_answer_pipe_reaches_eof_when_the_child_ends() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf()).unwrap();
    let (child, pipe) =
        supervisor.spawn_with_pipe(sh("exec cat <&3 >&4", work.path())).await.unwrap();
    let ChildPipe { to_child, mut from_child } = pipe;

    drop(to_child);
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(10), from_child.read_to_end(&mut rest))
        .await
        .expect("the answer pipe ends once the child has ended");
    assert_eq!(read.unwrap(), 0);
    assert_eq!(child.control.wait().await.code, Some(0));
}

#[tokio::test]
async fn a_child_started_later_does_not_keep_the_input_pipe_open() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf()).unwrap();
    let (first, pipe) =
        supervisor.spawn_with_pipe(sh("exec cat <&3 >&4", work.path())).await.unwrap();
    let (second, _second_pipe) =
        supervisor.spawn_with_pipe(sh("exec sleep 600", work.path())).await.unwrap();
    let ChildPipe { to_child, from_child: _ } = pipe;

    drop(to_child);
    let info = tokio::time::timeout(Duration::from_secs(10), first.control.wait())
        .await
        .expect("the first child ends although a second child runs");
    assert_eq!(info.code, Some(0));
    second.control.stop(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn a_missing_program_gives_an_error_with_the_pipe() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf()).unwrap();
    let spec = ProcessSpec {
        program: PathBuf::from("/nonexistent/yukioshi-pipe-test"),
        ..sh("true", work.path())
    };

    let result = supervisor.spawn_with_pipe(spec).await;
    assert!(matches!(result, Err(AgentError::Io(_))));
}

#[tokio::test]
async fn the_placeholders_name_fd_3_and_4_on_unix() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf()).unwrap();
    let script = "exec cat <&{child-read} >&{child-write}";
    let (child, pipe) = supervisor.spawn_with_pipe(sh(script, work.path())).await.unwrap();
    let ChildPipe { mut to_child, mut from_child } = pipe;

    to_child.write_all(b"ping\n").await.unwrap();
    drop(to_child);
    let mut answer = String::new();
    from_child.read_to_string(&mut answer).await.unwrap();
    assert_eq!(answer, "ping\n");
    let info = tokio::time::timeout(Duration::from_secs(10), child.control.wait())
        .await
        .expect("the child ends when its input ends");
    assert_eq!(info.code, Some(0));
}
