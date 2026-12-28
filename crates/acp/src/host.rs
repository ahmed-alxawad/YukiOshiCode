//! Starts the agent's one process when it is needed, and starts it again after it has ended.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use tokio::sync::Mutex;
use yukioshi_agent_protocol::{
    Access, AgentError, AgentKind, Isolation, ModelInfo, Policy, ProcessSpec, SandboxPlan, Spawner,
};

use crate::{
    launch::Launch,
    rpc::{Process, to_agent_error},
    wire,
};

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(60);
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(2);
/// How long a process that no session uses stays alive. Its start is paid again when it is needed.
pub(crate) const IDLE_LIMIT: Duration = Duration::from_secs(60);
/// How often the processes are looked at for idleness.
const REAP_EVERY: Duration = Duration::from_secs(5);

/// The idle step for one process: whether it is in use, when it became idle (kept from the last
/// step), and whether it has been idle for `IDLE_LIMIT` and must end.
pub(crate) fn next_idle(
    in_use: bool,
    idle_since: Option<Instant>,
    now: Instant,
) -> (Option<Instant>, bool) {
    if in_use {
        return (None, false);
    }
    let since = idle_since.unwrap_or(now);
    (Some(since), now.saturating_duration_since(since) >= IDLE_LIMIT)
}

/// The policy of the backend's own reads (version, models, probe): only reading, so the folder the
/// read starts in gets no write access.
pub(crate) fn reading_policy() -> Policy {
    Policy { access: Access::ReadOnly, ..Policy::default() }
}

/// The processes of one agent. Each one is started for a sandbox plan and a folder, so a job never
/// shares its process with a job that has another policy, endpoint or folder.
pub(crate) struct Host {
    launch: Launch,
    spawner: Arc<dyn Spawner>,
    processes: Mutex<Vec<Entry>>,
    /// Whether the reaper task runs for this host.
    reaping: AtomicBool,
}

type Key = (SandboxPlan, PathBuf);

/// One process of the host. A session that uses it holds a second reference, so the process is in
/// use while its count is above one.
struct Entry {
    key: Key,
    process: Arc<Process>,
    idle_since: Option<Instant>,
}

impl Host {
    pub(crate) fn new(launch: Launch, spawner: Arc<dyn Spawner>) -> Self {
        Self { launch, spawner, processes: Mutex::new(Vec::new()), reaping: AtomicBool::new(false) }
    }

    pub(crate) fn kind(&self) -> AgentKind {
        self.launch.kind
    }

    pub(crate) fn spawner(&self) -> Arc<dyn Spawner> {
        self.spawner.clone()
    }

    /// The mode that makes the program ask before it acts. None when the program does not ask.
    pub(crate) fn ask_mode(&self) -> Option<&'static str> {
        self.launch.ask_mode.filter(|_| self.launch.asks_before_actions)
    }

    /// Whether the program asks before it acts, so that its requests are answered by the policy.
    pub(crate) fn asks(&self) -> bool {
        self.launch.asks_before_actions
    }

    /// The live process for a plan and a folder. A new one is started and initialised when there is none.
    pub(crate) async fn process(
        self: &Arc<Self>,
        cwd: &Path,
        plan: &SandboxPlan,
    ) -> Result<Arc<Process>, AgentError> {
        let key = (plan.clone(), cwd.to_path_buf());
        let mut processes = self.processes.lock().await;
        if let Some(entry) =
            processes.iter().find(|entry| entry.key == key && entry.process.is_alive())
        {
            return Ok(entry.process.clone());
        }
        processes.retain(|entry| entry.key != key);
        let process = Arc::new(self.start(cwd, plan).await?);
        processes.push(Entry { key, process: process.clone(), idle_since: None });
        drop(processes);
        self.ensure_reaper();
        Ok(process)
    }

    /// Starts the reaper once, while the host has processes. It stops the ones that no session has
    /// used for `IDLE_LIMIT`.
    fn ensure_reaper(self: &Arc<Self>) {
        if self.reaping.swap(true, Ordering::SeqCst) {
            return;
        }
        let host = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REAP_EVERY).await;
                let Some(host) = host.upgrade() else { return };
                host.reap(Instant::now()).await;
                if !host.reaping.load(Ordering::SeqCst) {
                    return;
                }
            }
        });
    }

    /// One look at the processes: an idle one that has been idle long enough is stopped.
    async fn reap(&self, now: Instant) {
        let ended = {
            let mut processes = self.processes.lock().await;
            let mut ended = Vec::new();
            let mut kept = Vec::new();
            for mut entry in processes.drain(..) {
                if !entry.process.is_alive() {
                    continue;
                }
                let in_use = Arc::strong_count(&entry.process) > 1;
                let (idle_since, end) = next_idle(in_use, entry.idle_since, now);
                entry.idle_since = idle_since;
                if end {
                    ended.push(entry.process);
                } else {
                    kept.push(entry);
                }
            }
            *processes = kept;
            if processes.is_empty() {
                self.reaping.store(false, Ordering::SeqCst);
            }
            ended
        };
        for process in ended {
            process.stop(STOP_GRACE).await;
        }
    }

    /// Stops the processes that nothing uses now. A version check or a read ends this way, at once.
    pub(crate) async fn end_unused(&self) {
        let ended = {
            let mut processes = self.processes.lock().await;
            let (unused, used): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut *processes)
                .into_iter()
                .partition(|entry| Arc::strong_count(&entry.process) == 1);
            *processes = used;
            unused.into_iter().map(|entry| entry.process).collect::<Vec<_>>()
        };
        for process in ended {
            process.stop(STOP_GRACE).await;
        }
    }

    /// A live process to read what the agent reports (abilities, models). It only reads, so any
    /// live process will do; a process for the default plan starts when none is alive.
    pub(crate) async fn reading_process(
        self: &Arc<Self>,
        cwd: &Path,
    ) -> Result<Arc<Process>, AgentError> {
        let live = self
            .processes
            .lock()
            .await
            .iter()
            .find(|entry| entry.process.is_alive())
            .map(|entry| entry.process.clone());
        match live {
            Some(process) => Ok(process),
            None => {
                let plan = SandboxPlan::of_job(
                    self.launch.kind,
                    &reading_policy(),
                    None,
                    Isolation::Sandbox,
                );
                self.process(cwd, &plan).await
            }
        }
    }

    /// The models the agent listed the last time it reported them. Empty before any session.
    pub(crate) async fn models(&self) -> Vec<ModelInfo> {
        let processes = self.processes.lock().await;
        processes
            .iter()
            .map(|entry| entry.process.models())
            .find(|models| !models.is_empty())
            .unwrap_or_default()
    }

    pub(crate) async fn shutdown(&self) {
        let processes = std::mem::take(&mut *self.processes.lock().await);
        for entry in processes {
            entry.process.stop(STOP_GRACE).await;
        }
    }

    async fn start(&self, cwd: &Path, plan: &SandboxPlan) -> Result<Process, AgentError> {
        let spec = ProcessSpec {
            program: self.launch.program.clone(),
            args: self.launch.args.clone(),
            cwd: cwd.to_path_buf(),
            env_set: self.launch.env_set.clone(),
            env_remove: self.launch.env_remove.clone(),
            env_keep: Vec::new(),
        };
        let io = self
            .spawner
            .spawn_for(spec, plan)
            .await
            .map_err(|error| not_installed(error, &self.launch.program))?;
        let mut process = Process::start(io);
        let answer = process.call("initialize", initialize_params(), Some(HANDSHAKE_LIMIT)).await;
        let caps = answer
            .map_err(|err| to_agent_error(err, "the handshake"))
            .and_then(|result| wire::caps_from_initialize(&result).map_err(AgentError::Protocol));
        match caps {
            Ok(caps) => {
                process.caps = caps;
                Ok(process)
            }
            Err(err) => {
                process.stop(STOP_GRACE).await;
                Err(err)
            }
        }
    }
}

/// The client capabilities the backend offers. Reading files is offered; writing is not, because
/// each edit already asks for permission; terminals are not offered at all.
fn initialize_params() -> serde_json::Value {
    json!({
        "protocolVersion": wire::PROTOCOL_VERSION,
        "clientCapabilities": {
            "fs": { "readTextFile": true, "writeTextFile": false },
            "terminal": false
        },
        "clientInfo": { "name": "yukioshi", "version": env!("CARGO_PKG_VERSION") }
    })
}

/// A program that is not on this machine cannot be started by trying again, so the job says so.
fn not_installed(error: AgentError, program: &Path) -> AgentError {
    match error {
        AgentError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
            let name = program.file_stem().map_or_else(
                || "the agent".to_string(),
                |stem| stem.to_string_lossy().into_owned(),
            );
            AgentError::NotInstalled(name)
        }
        other => other,
    }
}

#[cfg(test)]
mod idle_tests {
    use yukioshi_agent_protocol::{AgentKind, SandboxPlan, testing::PlainSpawner};

    use super::*;

    #[test]
    fn a_process_in_use_is_kept_and_its_idle_time_starts_over() {
        let now = Instant::now();
        assert_eq!(next_idle(true, Some(now), now + IDLE_LIMIT), (None, false));
    }

    #[test]
    fn an_idle_process_ends_after_one_minute_and_not_before() {
        let start = Instant::now();
        let (since, end) = next_idle(false, None, start);
        assert_eq!((since, end), (Some(start), false));
        let (since, end) = next_idle(false, since, start + IDLE_LIMIT - Duration::from_secs(1));
        assert_eq!((since, end), (Some(start), false));
        let (_, end) = next_idle(false, since, start + IDLE_LIMIT);
        assert!(end);
    }

    /// A program that answers `initialize` like an agent and then waits for input, so that it is
    /// alive until it is stopped. It is a script of the system's own shell, not an agent: `sh` on
    /// Unix and Windows PowerShell on Windows, which has no `sh`.
    fn answering_program() -> Launch {
        let protocol = wire::PROTOCOL_VERSION.to_string();
        if cfg!(windows) {
            let script = r#"$line = [Console]::In.ReadLine()
$id = if ($line -match '"id":(\d+)') { $matches[1] } else { '0' }
[Console]::Out.WriteLine('{"jsonrpc":"2.0","id":' + $id + ',"result":{"protocolVersion":PV}}')
[Console]::Out.Flush()
while ($null -ne [Console]::In.ReadLine()) { }"#
                .replace("PV", &protocol);
            let mut launch = Launch::antigravity(PathBuf::from("powershell.exe"), Vec::new());
            launch.args = vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                script.into(),
            ];
            return launch;
        }
        let script = r#"read -r line
id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":PV}}\n' "$id"
while read -r _; do :; done"#
            .replace("PV", &protocol);
        let mut launch = Launch::antigravity(PathBuf::from("/bin/sh"), Vec::new());
        launch.args = vec!["-c".into(), script.into()];
        launch
    }

    #[tokio::test]
    async fn an_idle_process_is_ended_and_a_probe_only_process_ends_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let plan = SandboxPlan::of_job(
            AgentKind::Antigravity,
            &reading_policy(),
            None,
            Isolation::Sandbox,
        );
        let host = Arc::new(Host::new(answering_program(), Arc::new(PlainSpawner)));

        // A probe that nothing uses ends its process at once.
        let probe = host.reading_process(folder.path()).await.expect("the probe starts");
        drop(probe);
        host.end_unused().await;
        assert!(host.processes.lock().await.is_empty());

        // A process that a session starts stays while it is in use, and ends after the idle limit.
        let process = host.process(folder.path(), &plan).await.expect("the process starts");
        assert!(process.is_alive());
        host.reap(Instant::now()).await;
        assert_eq!(host.processes.lock().await.len(), 1, "in use, so kept");
        drop(process);
        let start = Instant::now();
        host.reap(start).await;
        host.reap(start + IDLE_LIMIT).await;
        assert!(host.processes.lock().await.is_empty(), "idle for the limit, so ended");
    }
}
