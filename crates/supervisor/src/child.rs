//! One running child: its exit, its stderr and its end. A single task, `supervise`,
//! waits for the exit, ends the rest of the tree and reaps the child.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Child as ProcessChild;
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

/// A second pipe of a child, for a protocol that does not fit stdin and stdout. The child
/// reads `to_child` on fd 3 and writes `from_child` on fd 4. Both end when the child ends.
pub struct ChildPipe {
    pub to_child: Box<dyn AsyncWrite + Send + Unpin>,
    pub from_child: Box<dyn AsyncRead + Send + Unpin>,
}

pub(crate) struct Child {
    pid: Option<u32>,
    group: Group,
    tail: Arc<Mutex<StderrTail>>,
    done: watch::Receiver<Option<ExitInfo>>,
}

/// Starts the program of `spec` with `token` as its mark. `record` is removed when the child has ended.
/// With `extra_pipe`, the child also gets a `ChildPipe`; without it, no pipe is made.
pub(crate) async fn start(
    spec: &ProcessSpec,
    token: &str,
    record: PathBuf,
    registry: &Registry,
    extra_pipe: bool,
) -> Result<(ChildIo, Option<ChildPipe>), AgentError> {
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
    let pipe = if extra_pipe { Some(platform::attach_extra_pipe(&mut cmd)?) } else { None };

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

    let control = Child { pid, group, tail, done: done_rx };
    let io =
        ChildIo { stdin: Box::new(stdin), stdout: Box::new(stdout), control: Arc::new(control) };
    Ok((io, pipe))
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

    async fn stop(&self, grace: Duration) -> ExitInfo {
        self.group.signal_polite();
        if let Some(info) = exit_within(self.done.clone(), Some(grace)).await {
            return info;
        }
        self.group.force();
        exit_within(self.done.clone(), Some(FORCE_WAIT)).await.unwrap_or_default()
    }
}
