//! Helpers for the tests of the other crates.

use std::{
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};

use crate::parts::*;

/// Starts a process without any supervision. It stands in for the sandboxed spawner of the
/// program, so `enforces_sandbox` is true; `UnsandboxedSpawner` is the same without it.
pub struct PlainSpawner;

/// `PlainSpawner` with no outer sandbox: `enforces_sandbox` is false.
pub struct UnsandboxedSpawner;

#[async_trait]
impl Spawner for UnsandboxedSpawner {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        PlainSpawner.spawn(spec).await
    }
}

struct PlainChild {
    pid: Option<u32>,
    stderr: Arc<Mutex<String>>,
    exit: watch::Receiver<Option<ExitInfo>>,
    kill: mpsc::Sender<()>,
}

#[async_trait]
impl Spawner for PlainSpawner {
    fn enforces_sandbox(&self) -> bool {
        true
    }

    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .envs(&spec.env_set)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for name in &spec.env_remove {
            command.env_remove(name);
        }
        let mut child = command.spawn()?;
        let missing = || AgentError::Protocol("a pipe of the test process is missing".into());
        let stdin = child.stdin.take().ok_or_else(missing)?;
        let stdout = child.stdout.take().ok_or_else(missing)?;
        let pipe = child.stderr.take().ok_or_else(missing)?;

        let stderr = Arc::new(Mutex::new(String::new()));
        let text = stderr.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(pipe).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(mut text) = text.lock() {
                    text.push_str(&line);
                    text.push('\n');
                }
            }
        });

        let pid = child.id();
        let (kill, mut killed) = mpsc::channel(1);
        let (done, exit) = watch::channel(None);
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                _ = killed.recv() => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            let code = status.ok().and_then(|status| status.code());
            let _ = done.send(Some(ExitInfo { code, signal: None }));
        });

        Ok(ChildIo {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(PlainChild { pid, stderr, exit, kill }),
        })
    }
}

#[async_trait]
impl ChildControl for PlainChild {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn stderr_tail(&self) -> String {
        self.stderr.lock().map(|text| text.clone()).unwrap_or_default()
    }

    async fn wait(&self) -> ExitInfo {
        let mut exit = self.exit.clone();
        match exit.wait_for(Option::is_some).await {
            Ok(info) => info.clone().unwrap_or_default(),
            Err(_) => ExitInfo::default(),
        }
    }

    async fn stop(&self, grace: Duration) -> ExitInfo {
        if let Ok(info) = tokio::time::timeout(grace, self.wait()).await {
            return info;
        }
        let _ = self.kill.send(()).await;
        self.wait().await
    }
}
