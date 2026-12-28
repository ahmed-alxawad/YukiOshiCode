//! Puts the parts together and runs until there is a reason to end.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Map, Value};
use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_claude::ClaudeAdapter;
use yukioshi_agent_codex::CodexAdapter;
use yukioshi_agent_engine::{Clock, Engine, Parts, SystemClock};
use yukioshi_agent_protocol::{
    Adapter, AgentKind, AgentSandbox, ChildIo, Handler, Isolation, Peer, ProcessSpec, Reply,
    RpcError, SandboxPlan, Spawner, StoreError,
};
use yukioshi_agent_router::QuotaPlanner;
use yukioshi_agent_sandbox::{
    HiddenFolders, Layout, RelayOptions, Sandbox, Setting, WindowsOptions, windows_state_folder,
};
use yukioshi_agent_store::FileStore;
use yukioshi_agent_supervisor::{KeptEnv, Supervisor, find_program};
use yukioshi_agent_transport::{Endpoint, Server, serve_checked};

use crate::{
    idle::Idle,
    installed::{Installed, ProgramSlot},
    log::{self, Log},
    mask::{Masker, MaskingStore},
    options::{Options, Program},
    safety::Live,
    signals::Signals,
    terminals::Terminals,
    watchdog::Ready,
};

/// How often it is checked whether the backend is still needed.
const LOOK: Duration = Duration::from_millis(200);

/// All agents the backend can drive. `scratch` is a folder for processes that belong to no
/// project.
/// The program slot of every agent, each holding the program the user chose, if any.
fn program_slots(programs: &[Program]) -> BTreeMap<AgentKind, ProgramSlot> {
    [AgentKind::Claude, AgentKind::Codex, AgentKind::Antigravity, AgentKind::Opencode]
        .into_iter()
        .map(|agent| {
            let program = programs.iter().find(|program| program.agent == agent);
            (agent, Arc::new(Mutex::new(program.map(|program| program.program.clone()))))
        })
        .collect()
}

/// All agents the backend can drive. `scratch` is a folder for processes that belong to no
/// project. Whether an ACP agent runs sandboxed is read at each session's open, not here.
fn adapters(
    spawner: &Arc<dyn Spawner>,
    scratch: &Path,
    slots: &BTreeMap<AgentKind, ProgramSlot>,
    sandbox: &Sandbox,
) -> Vec<Arc<dyn Adapter>> {
    let (claude, codex, agy, opencode) =
        (spawner.clone(), spawner.clone(), spawner.clone(), spawner.clone());
    let scratch = scratch.to_path_buf();
    let opencode_config = scratch.clone();
    let slot = |agent| slots.get(&agent).cloned().unwrap_or_default();
    let sandboxed: Arc<dyn Fn() -> bool + Send + Sync> = {
        let sandbox = sandbox.clone();
        Arc::new(move || sandbox.enforces())
    };
    let agy_sandboxed = sandboxed.clone();
    vec![
        Installed::adapter(AgentKind::Claude, "claude", slot(AgentKind::Claude), move |program| {
            Arc::new(ClaudeAdapter::new(claude.clone(), program, scratch.clone()))
        }),
        Installed::adapter(AgentKind::Codex, "codex", slot(AgentKind::Codex), move |program| {
            Arc::new(CodexAdapter::new(codex.clone(), program))
        }),
        Installed::adapter(
            AgentKind::Antigravity,
            "agy",
            slot(AgentKind::Antigravity),
            move |program| {
                let launch = Launch::antigravity(program, Vec::new());
                Arc::new(
                    AcpAdapter::new(launch, agy.clone()).with_live_sandbox(agy_sandboxed.clone()),
                )
            },
        ),
        Installed::adapter(
            AgentKind::Opencode,
            "opencode",
            slot(AgentKind::Opencode),
            move |program| {
                let launch = Launch::opencode_for(program, &opencode_config);
                Arc::new(
                    AcpAdapter::new(launch, opencode.clone()).with_live_sandbox(sandboxed.clone()),
                )
            },
        ),
    ]
}

fn socket(folder: &Path) -> Endpoint {
    if cfg!(windows) {
        // Pipe names are shared by all users of the computer.
        let user = std::env::var("USERNAME").unwrap_or_default();
        let user: String = user.chars().filter(char::is_ascii_alphanumeric).collect();
        Endpoint::Path(folder.join(format!("yukioshi-agentd-{user}.sock")))
    } else {
        Endpoint::Path(folder.join("agentd.sock"))
    }
}

/// The folder of the job tools' endpoints, one per job.
const JOB_TOOLS_FOLDER: &str = "yukioshi-jobs";

/// The engine as the clients reach it: their `hello` may name folders that no job may read.
struct Greeting {
    inner: Arc<Engine>,
    folders: HiddenFolders,
    /// `hello` says whether the named folders are really hidden from jobs.
    sandbox: Sandbox,
}

#[async_trait::async_trait]
impl Handler for Greeting {
    async fn call(&self, peer: &Peer, method: &str, params: Value) -> Result<Reply, RpcError> {
        self.inner.call(peer, method, params).await
    }

    fn greeted(&self, params: &Value) -> Result<(), RpcError> {
        add_hidden(&self.folders, params)
    }

    fn hello_extras(&self) -> Map<String, Value> {
        let mut extras = self.inner.hello_extras();
        // False without a working sandbox: then nothing is hidden, and the client must say so.
        extras.insert("hide_folders".into(), Value::Bool(self.sandbox.enforces()));
        extras
    }
}

/// Adds the folders that `hello` names in `hide_folders`. The list only grows.
fn add_hidden(folders: &HiddenFolders, params: &Value) -> Result<(), RpcError> {
    let Some(named) = params.get("hide_folders") else { return Ok(()) };
    let refuse = |why: String| RpcError::new(RpcError::INVALID_PARAMS, why);
    let named: Vec<PathBuf> = serde_json::from_value(named.clone())
        .map_err(|_| refuse("\"hide_folders\" is a list of folders".into()))?;
    folders.add(&named).map_err(|error| refuse(format!("cannot hide the folders: {error}")))
}

/// The user's home folder. Windows does not set `HOME`: there it is `USERPROFILE`, which is also
/// where the local server keeps its folders.
pub(crate) fn home_folder(
    windows: bool,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let profile = windows.then(|| env("USERPROFILE")).flatten();
    profile.or_else(|| env("HOME")).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The sandbox of this backend. With it on, the home folder must be known: secrets are hidden there.
fn sandbox_of(options: &Options) -> Result<Sandbox, String> {
    let home = match options.sandbox {
        Setting::On => home_folder(cfg!(windows), |name| std::env::var_os(name)).ok_or_else(|| {
            "HOME is not set, so the agent sandbox cannot find the home folder: set HOME and start again".to_owned()
        })?,
        Setting::Off => PathBuf::new(),
    };
    let layout = Layout {
        home,
        backend: options.data_dir.clone(),
        job_tools: options.data_dir.with_file_name(JOB_TOOLS_FOLDER),
    };
    // The forwarder that runs inside a `service` sandbox is this program, answering `--relay-forward`.
    // Its log lines hold host names only.
    let relay = RelayOptions {
        forwarder: std::env::current_exe().ok(),
        hosts: options.allow_hosts.clone(),
        log: Some(std::sync::Arc::new(|line: String| eprintln!("yukioshi-agentd relay: {line}"))),
        names: Default::default(),
    };
    let sandbox = Sandbox::new(options.sandbox, layout)
        .with_relay_options(relay)
        .with_hidden_file(options.data_dir.join("agents").join("hidden-folders.json"));
    sandbox.set_require_agent_sandbox(options.require_agent_sandbox);
    Ok(match windows_sandbox(options) {
        Some(windows) => sandbox.with_windows(windows),
        None => sandbox,
    })
}

/// The Windows sandbox, when the user's start option turns it on. Its launcher is expected next to
/// this program, as the installer puts it. If the file is not there, Windows jobs are refused with
/// the reason; nothing falls back to running without the sandbox.
fn windows_sandbox(options: &Options) -> Option<WindowsOptions> {
    if !options.windows_sandbox {
        return None;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    Some(WindowsOptions { launcher: launcher_beside(&exe) })
}

/// The launcher's path, next to the backend program `exe`.
fn launcher_beside(exe: &Path) -> PathBuf {
    let name =
        if cfg!(windows) { "yukioshi-sandbox-windows.exe" } else { "yukioshi-sandbox-windows" };
    exe.with_file_name(name)
}

/// The launcher's call that takes back what earlier jobs left, or `None` when there is nothing to do
/// it with or nothing was ever granted.
fn sweep_command(launcher: PathBuf, data_dir: &Path) -> Option<std::process::Command> {
    let state = windows_state_folder(data_dir);
    if !launcher.is_file() || !state.is_dir() {
        return None;
    }
    let mut command = std::process::Command::new(launcher);
    command.arg("--sweep").arg(state);
    #[cfg(windows)]
    {
        // Without it a console window opens for a moment.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    Some(command)
}

/// Runs the sweep beside the start, which it must not delay. A job that starts meanwhile waits for
/// the launcher's own lock. A failure is logged: the next job's start sweeps again.
fn sweep_grants(launcher: PathBuf, data_dir: &Path) {
    let Some(mut command) = sweep_command(launcher, data_dir) else { return };
    let swept =
        std::thread::Builder::new().name("sweep-grants".into()).spawn(move || {
            match command.output() {
                Ok(output) if output.status.success() && output.stderr.is_empty() => {}
                Ok(output) => tracing::warn!(
                    status = %output.status,
                    message = %String::from_utf8_lossy(&output.stderr).trim(),
                    "not every Windows grant of an earlier job was taken back"
                ),
                Err(error) => {
                    tracing::warn!(%error, "cannot take back the Windows grants of earlier jobs")
                }
            }
        });
    if let Err(error) = swept {
        tracing::warn!(%error, "cannot take back the Windows grants of earlier jobs");
    }
}

/// How long a start waits for a backend that is ending to release the job store.
const STORE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
const STORE_LOOK: std::time::Duration = std::time::Duration::from_millis(50);

/// Opens the job store. An ending backend removes its socket before it releases the store, so a
/// client can start this backend in between: the lock is waited for, for a bounded time. On Unix a
/// socket that is still there means the other backend goes on serving, and the start fails at once.
async fn open_store(folder: &Path) -> Result<FileStore, StoreError> {
    let serving = matches!(socket(folder), Endpoint::Path(path) if path.exists());
    let deadline = tokio::time::Instant::now() + STORE_WAIT;
    loop {
        match FileStore::open(folder) {
            Err(StoreError::Io(error))
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && !serving
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(STORE_LOOK).await;
            }
            opened => return opened,
        }
    }
}

pub async fn run(options: Options, ready: Ready) -> Result<(), String> {
    let folder = options.data_dir.join("agents");
    let at = |what: &str, error: &dyn std::fmt::Display| format!("{what}: {error}");
    let masker = Arc::new(Masker::new()?);
    // Opening the store takes the lock: from here on this is the only backend of the folder.
    let store = open_store(&folder).await.map_err(|e| at("cannot open the job store", &e))?;
    crate::watchdog::hang_if_test_asks();
    let log = Log::open(folder.join("agentd.log"), log::LIMIT, masker.clone())
        .map_err(|e| at("cannot open the log file", &e))?;
    tracing_subscriber::fmt().with_writer(log).with_ansi(false).init();
    if options.sandbox == Setting::Off {
        tracing::warn!(
            "agent sandbox is OFF: background agents run without it, by the user's setting"
        );
    }
    let sandbox = sandbox_of(&options)?;
    if cfg!(windows) && !options.windows_sandbox {
        tracing::warn!(
            "Windows sandbox is off: every Windows job is refused until yukioshi-agentd is started with --windows-sandbox on"
        );
    }
    if options.windows_sandbox && !cfg!(windows) {
        tracing::warn!("--windows-sandbox has no effect on this system");
    }
    // Found before the working folder changes.
    let program = std::env::current_exe();
    let backend = program
        .as_ref()
        .map(PathBuf::clone)
        .map_err(|e| at("cannot find the backend program", e))?;
    // Windows only: a job that was stopped by force, or with its backend, left its grants behind. This
    // runs even with the Windows sandbox turned off now, since they were made while it was on.
    if cfg!(windows) {
        sweep_grants(launcher_beside(&backend), &options.data_dir);
    }
    // So that no program or file is ever taken from a project.
    std::env::set_current_dir(&folder).map_err(|e| at("cannot enter the agents folder", &e))?;
    let supervisor = Supervisor::start(folder.join("processes"), sandbox.clone())
        .map_err(|e| at("cannot start the process supervisor", &e))?
        .with_kept_env(options.env_keep.clone());
    // Only macOS: Linux's sandbox and Windows's job object end the children with this process.
    #[cfg(target_os = "macos")]
    let supervisor = supervisor.with_exit_watcher(backend.clone());
    let kept_env: KeptEnv = supervisor.kept_env_handle();
    let members = supervisor.membership();
    let sandboxed: Arc<dyn Spawner> =
        Arc::new(WithSandbox { inner: Arc::new(supervisor), sandbox: sandbox.clone() });
    // The optional VM: only the user's own start option turns it on, jobs asking for it never fall back.
    let vm = crate::vm::Connection::connect(options.vm.clone(), options.allow_hosts.clone())
        .await
        .with_own_programs(options.programs.iter().map(|program| program.agent).collect())
        .with_hidden_folders(sandbox.hidden_folders());
    // Every job runs in the VM when the user turned it on for all jobs: the job records say so.
    let isolation_floor = if vm.runs_every_job() { Isolation::Docker } else { Isolation::Sandbox };
    let supervisor: Arc<dyn Spawner> = Arc::new(crate::vm::Routed::new(sandboxed, vm));
    let slots = program_slots(&options.programs);
    let live_sandbox = sandbox.clone();
    let hidden_folders = sandbox.hidden_folders();
    let greeting_sandbox = sandbox.clone();

    let terminals = Arc::new(
        Terminals::new(&folder.join("terminals"), program, sandbox)
            .keeping_running(options.keep_running),
    );
    match terminals.adopt().await {
        Ok(found) => tracing::info!(count = found.len(), "terminals still running from before"),
        Err(error) => tracing::warn!(%error, "cannot find the terminals still running"),
    }
    let engine = Engine::open(Parts {
        store: Arc::new(MaskingStore::new(store, masker)),
        adapters: adapters(&supervisor, &folder.join("scratch"), &slots, &live_sandbox),
        planner: Arc::new(QuotaPlanner),
        terminals: Some(terminals.clone()),
        in_terminal: Some(terminals),
        clock: Arc::new(SystemClock),
        worktrees: options.data_dir.join("agent-worktrees"),
        max_running: options.max_running,
        git: find_program("git").ok(),
        known: Default::default(),
        isolation_floor,
    })
    .await
    .map_err(|e| at("cannot load the jobs", &e))?;
    // Beside the backend folder, not inside it: the agents' sandboxes may see their own job's
    // endpoint folder, and the backend folder stays hidden from them.
    let job_tools = options.data_dir.with_file_name(JOB_TOOLS_FOLDER);
    engine
        .enable_job_tools(job_tools, backend, yukioshi_agent_jobtools::guard::Limits::default())
        .await
        .map_err(|e| at("cannot start the job tools", &e))?;
    engine.keep_time();
    // The settings the user can read and change while the backend runs, all of them shared with the parts above.
    let live = Live::new(live_sandbox, kept_env, slots, engine.job_limit(), options.keep_running)
        .with_vm(options.vm.as_ref());
    engine.set_safety(Arc::new(live)).map_err(|e| at("cannot hold the safety settings", &e))?;

    let mut signals = Signals::listen().map_err(|e| at("cannot listen for signals", &e))?;
    let endpoint = if options.stdio { Endpoint::Stdio } else { socket(&folder) };
    let handler = Arc::new(Greeting {
        inner: engine.clone(),
        folders: hidden_folders,
        sandbox: greeting_sandbox,
    });
    let server = match serve_checked(endpoint, handler, members).await {
        Ok(server) => server,
        Err(error) => {
            // The jobs were resumed already.
            engine.shutdown().await;
            return Err(at("cannot listen", &error));
        }
    };
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "ready");
    ready.ready();
    let reason = wait_for_end(&options, &engine, &server, &mut signals).await;
    tracing::info!(reason, "ending");
    if let Err(error) = server.stop().await {
        tracing::warn!(%error, "the server did not stop cleanly");
    }
    engine.shutdown().await;
    Ok(())
}

async fn wait_for_end(
    options: &Options,
    engine: &Engine,
    server: &Server,
    signals: &mut Signals,
) -> &'static str {
    let mut drained = engine.drained();
    let busy = engine.busy();
    let mut idle = Idle::default();
    let mut look = tokio::time::interval(LOOK);
    loop {
        tokio::select! {
            () = signals.ended() => return "told to end",
            _ = drained.wait_for(|drained| *drained) => return "replaced by a newer backend",
            _ = look.tick() => {}
        }
        let clients = server.clients();
        if options.stdio && server.served() > 0 && clients == 0 {
            return "the client is gone";
        }
        if !options.keep_running && idle.over(SystemClock.now(), *busy.borrow(), clients) {
            return "not needed for ten minutes";
        }
    }
}

/// The supervisor, told whether the outer sandbox enforces the children's network. The adapters
/// read that before they accept the `service` network level.
struct WithSandbox {
    inner: Arc<dyn Spawner>,
    /// Read at each call, so that a change of the user's setting applies to the next child.
    sandbox: Sandbox,
}

#[async_trait::async_trait]
impl Spawner for WithSandbox {
    async fn spawn(
        &self,
        spec: ProcessSpec,
    ) -> Result<ChildIo, yukioshi_agent_protocol::AgentError> {
        self.inner.spawn(spec).await
    }

    async fn spawn_for(
        &self,
        spec: ProcessSpec,
        plan: &SandboxPlan,
    ) -> Result<ChildIo, yukioshi_agent_protocol::AgentError> {
        self.inner.spawn_for(spec, plan).await
    }

    async fn agent_sandbox(
        &self,
        cwd: &Path,
        plan: &SandboxPlan,
    ) -> Result<AgentSandbox, yukioshi_agent_protocol::AgentError> {
        self.inner.agent_sandbox(cwd, plan).await
    }

    fn enforces_sandbox(&self) -> bool {
        self.sandbox.enforces()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_home_folder_on_windows_is_the_user_profile() {
        let both = |name: &str| match name {
            "HOME" => Some("/home/u".into()),
            "USERPROFILE" => Some(r"C:\Users\u".into()),
            _ => None,
        };
        let windows_only = |name: &str| (name == "USERPROFILE").then(|| r"C:\Users\u".into());
        let folder = |path: &str| Some(std::path::PathBuf::from(path));
        assert_eq!(super::home_folder(true, windows_only), folder(r"C:\Users\u"));
        assert_eq!(super::home_folder(true, both), folder(r"C:\Users\u"));
        assert_eq!(super::home_folder(false, both), folder("/home/u"));
        assert_eq!(super::home_folder(false, windows_only), None);
    }

    #[test]
    fn hello_adds_folders_to_hide_and_refuses_what_is_none() {
        let folders = HiddenFolders::default();
        let here = std::env::temp_dir().join("server");
        add_hidden(&folders, &serde_json::json!({ "hide_folders": [here] })).unwrap();
        add_hidden(&folders, &serde_json::json!({})).unwrap();
        add_hidden(&folders, &serde_json::json!({ "hide_folders": [] })).unwrap();
        assert_eq!(folders.folders(), vec![here.clone()]);
        for bad in
            [serde_json::json!(["relative"]), serde_json::json!("text"), serde_json::json!(["/"])]
        {
            assert!(
                add_hidden(&folders, &serde_json::json!({ "hide_folders": bad })).is_err(),
                "{bad}"
            );
        }
        assert_eq!(folders.folders(), vec![here]);
    }

    use super::*;

    #[test]
    fn grants_are_swept_only_with_a_launcher_and_a_state_folder() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let launcher = folder.path().join("launcher");
        let data = folder.path().join("data");
        std::fs::write(&launcher, "").expect("launcher");
        assert!(sweep_command(launcher.clone(), &data).is_none(), "nothing was granted yet");
        std::fs::create_dir_all(windows_state_folder(&data)).expect("state folder");
        assert!(sweep_command(folder.path().join("missing"), &data).is_none());
        let command = sweep_command(launcher, &data).expect("a sweep");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [std::ffi::OsStr::new("--sweep"), windows_state_folder(&data).as_os_str()]
        );
    }

    #[test]
    fn the_launcher_is_looked_for_next_to_the_backend() {
        let expected = if cfg!(windows) {
            "/opt/yukioshi/yukioshi-sandbox-windows.exe"
        } else {
            "/opt/yukioshi/yukioshi-sandbox-windows"
        };
        let found = launcher_beside(Path::new("/opt/yukioshi/yukioshi-agentd"));
        assert_eq!(found, PathBuf::from(expected));
        // With no program path, the launcher is a relative name, which the sandbox refuses.
        assert!(!launcher_beside(Path::new("")).is_absolute());
    }
}
