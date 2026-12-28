//! Windows only: a stop asks the child to end by closing its input, so a child that reads its
//! input to the end ends by itself, long before the grace period.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use yukioshi_agent_protocol::{ChildIo, ProcessSpec, Spawner};
use yukioshi_agent_sandbox::{Layout, Sandbox, Setting, WindowsOptions};
use yukioshi_agent_supervisor::Supervisor;

/// The sandbox of the tests: the state folder is YukiOshi's own and stays hidden from the children.
fn sandbox_for(state: &Path) -> Sandbox {
    let layout = Layout {
        home: state.join("no-home"),
        backend: state.to_path_buf(),
        job_tools: state.join("jobs"),
    };
    // The launcher is a binary of the sandbox crate, so the backend workflow builds it and names it
    // in YUKIOSHI_SANDBOX_WINDOWS_LAUNCHER; the test program's folders are searched otherwise.
    let launcher = std::env::var_os("YUKIOSHI_SANDBOX_WINDOWS_LAUNCHER")
        .map(PathBuf::from)
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            exe.ancestors()
                .skip(1)
                .take(4)
                .map(|folder| folder.join("yukioshi-sandbox-windows.exe"))
                .find(|candidate| candidate.is_file())
        })
        .expect("yukioshi-sandbox-windows.exe is not built: build -p yukioshi-agent-sandbox --bin yukioshi-sandbox-windows and set YUKIOSHI_SANDBOX_WINDOWS_LAUNCHER");
    Sandbox::new(Setting::On, layout).with_windows(WindowsOptions { launcher })
}

#[tokio::test]
async fn stop_closes_the_input_of_a_child_that_reads_to_the_end() {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let supervisor =
        Supervisor::start(state.path().to_path_buf(), sandbox_for(state.path())).unwrap();
    // findstr reads its input to the end and then returns.
    let command = ProcessSpec {
        program: PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec is set on Windows")),
        args: vec!["/C".into(), "findstr .*".into()],
        cwd: work.path().to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let ChildIo { control, .. } = supervisor.spawn(command).await.unwrap();

    let started = Instant::now();
    control.stop(Duration::from_secs(20)).await;

    assert!(started.elapsed() < Duration::from_secs(10), "the grace period was waited out");
}
