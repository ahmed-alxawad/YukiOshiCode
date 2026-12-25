//! One running child: its exit, its stderr and its end. A single task, `supervise`,
//! waits for the exit, ends the rest of the tree and reaps the child.

use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::AsyncWrite;
use tokio::process::{Child as ProcessChild, ChildStdin};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use yukioshi_agent_protocol::{AgentError, ChildControl, ChildIo, ExitInfo, ProcessSpec};

use crate::env::child_env;
use crate::platform::{self, Group};
use crate::registry::Registry;
use crate::stderr::{self, StderrTail};
use crate::sweep;

/// How long `stop` waits for a forced end to be reaped.
const FORCE_WAIT: Duration = Duration::from_secs(5);
/// How long stderr may still deliver its last bytes after the child ended.
const STDERR_DRAIN: Duration = Duration::from_secs(1);

pub(crate) struct Child {
    pid: Option<u32>,
    group: Group,
    input: Input,
    tail: Arc<Mutex<StderrTail>>,
    done: watch::Receiver<Option<ExitInfo>>,
}

/// The child's input. `stop` closes it first, so a child that reads its input to the end can finish
/// by itself before any signal is sent.
#[derive(Clone)]
pub(crate) struct Input {
    pipe: Arc<Mutex<Option<ChildStdin>>>,
}

impl Input {
    fn close(&self) {
        // Dropping the pipe closes it; the lock is only held to take it out.
        let pipe = self.pipe.lock().unwrap_or_else(PoisonError::into_inner).take();
        drop(pipe);
    }

    fn with_pipe<T>(
        &self,
        use_pipe: impl FnOnce(&mut ChildStdin) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let mut pipe = self.pipe.lock().unwrap_or_else(PoisonError::into_inner);
        match pipe.as_mut() {
            Some(pipe) => use_pipe(pipe),
            None => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the input of the child is closed, because it was stopped",
            ))),
        }
    }
}

impl AsyncWrite for Input {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.with_pipe(|pipe| Pin::new(pipe).poll_write(cx, buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.with_pipe(|pipe| Pin::new(pipe).poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.pipe.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            Some(pipe) => Pin::new(pipe).poll_shutdown(cx),
            None => Poll::Ready(Ok(())),
        }
    }
}

/// Starts the program of `spec` with `token` as its mark. `record` is removed when the child has ended.
pub(crate) async fn start(
    spec: &ProcessSpec,
    token: &str,
    record: PathBuf,
    registry: &Registry,
) -> Result<ChildIo, AgentError> {
    let mut cmd = tokio::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(child_env(spec, token))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    platform::configure(&mut cmd);

    let (mut child, group) = spawn_grouped(&mut cmd, token, registry)?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        group.force();
        let _ = child.start_kill();
        return Err(AgentError::Protocol("a pipe of the new child is missing".into()));
    };

    let tail = Arc::new(Mutex::new(StderrTail::default()));
    let reader = stderr::read_into(stderr, tail.clone());
    let (done_tx, done_rx) = watch::channel(None);
    let pid = child.id();
    tokio::spawn(supervise(child, group.clone(), done_tx, reader, record));

    let input = Input { pipe: Arc::new(Mutex::new(Some(stdin))) };
    let control = Child { pid, group, input: input.clone(), tail, done: done_rx };
    Ok(ChildIo { stdin: Box::new(input), stdout: Box::new(stdout), control: Arc::new(control) })
}

/// Starts the child and puts its group in the registry. The registry is locked from before the
/// spawn until the group is in it, so a membership check cannot miss a child that already runs.
fn spawn_grouped(
    cmd: &mut tokio::process::Command,
    token: &str,
    registry: &Registry,
) -> Result<(ProcessChild, Group), AgentError> {
    let mut live = registry.lock();
    let mut child = cmd.spawn()?;
    match Group::new(&child, token, &mut live) {
        Ok(group) => Ok((child, group)),
        Err(error) => {
            // Never run uncontained: a child that cannot be grouped is ended at once.
            let _ = child.start_kill();
            Err(error.into())
        }
    }
}

/// Waits for the child to exit, ends whatever it left running, then reaps it and
/// publishes the exit. Only this task reaps the child.
async fn supervise(
    mut child: ProcessChild,
    group: Group,
    done: watch::Sender<Option<ExitInfo>>,
    reader: JoinHandle<()>,
    record: PathBuf,
) {
    platform::exited(&mut child).await;
    group.signal_polite();
    tokio::time::sleep(platform::TREE_GRACE).await;
    group.force();
    group.close();
    let info = match child.wait().await {
        Ok(status) => platform::exit_info(&status),
        // The status is gone with the error; the caller sees an exit with no code or signal.
        Err(_) => ExitInfo::default(),
    };
    let _ = tokio::time::timeout(STDERR_DRAIN, reader).await;
    sweep::forget(&record);
    done.send_replace(Some(info));
}

/// Waits for the exit, or for `limit` to pass.
async fn exit_within(
    mut done: watch::Receiver<Option<ExitInfo>>,
    limit: Option<Duration>,
) -> Option<ExitInfo> {
    let exited =
        async move { done.wait_for(Option::is_some).await.ok().and_then(|info| info.clone()) };
    match limit {
        Some(limit) => tokio::time::timeout(limit, exited).await.ok().flatten(),
        None => exited.await,
    }
}

#[async_trait]
impl ChildControl for Child {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn stderr_tail(&self) -> String {
        self.tail.lock().unwrap_or_else(PoisonError::into_inner).text()
    }

    async fn wait(&self) -> ExitInfo {
        exit_within(self.done.clone(), None).await.unwrap_or_default()
    }

    /// Closes the input, then sends the polite signal; the grace time is split between the two, and
    /// each wait ends as soon as the child has ended.
    async fn stop(&self, grace: Duration) -> ExitInfo {
        let first = grace / 2;
        self.input.close();
        if let Some(info) = exit_within(self.done.clone(), Some(first)).await {
            return info;
        }
        self.group.signal_polite();
        if let Some(info) = exit_within(self.done.clone(), Some(grace - first)).await {
            return info;
        }
        self.group.force();
        exit_within(self.done.clone(), Some(FORCE_WAIT)).await.unwrap_or_default()
    }
}
