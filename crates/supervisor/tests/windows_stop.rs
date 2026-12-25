//! Windows only: a stop asks the child to end by closing its input, so a child that reads its
//! input to the end ends by itself, long before the grace period.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use yukioshi_agent_protocol::{ChildIo, ProcessSpec, Spawner};
use yukioshi_agent_supervisor::Supervisor;

#[tokio::test]
async fn stop_closes_the_input_of_a_child_that_reads_to_the_end() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::start(state.path().to_path_buf()).unwrap();
    // findstr reads its input to the end and then returns.
    let command = ProcessSpec {
        program: PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec is set on Windows")),
        args: vec!["/C".into(), "findstr .*".into()],
        cwd: work.path().to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
    };
    let ChildIo { control, .. } = supervisor.spawn(command).await.unwrap();

    let started = Instant::now();
    control.stop(Duration::from_secs(20)).await;

    assert!(started.elapsed() < Duration::from_secs(10), "the grace period was waited out");
}
