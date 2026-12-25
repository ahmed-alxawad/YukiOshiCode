//! Puts the parts together and runs until there is a reason to end.

use std::{path::Path, sync::Arc, time::Duration};

use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_claude::ClaudeAdapter;
use yukioshi_agent_codex::CodexAdapter;
use yukioshi_agent_engine::{Clock, Engine, Parts, SystemClock};
use yukioshi_agent_protocol::{Adapter, AgentKind, Spawner};
use yukioshi_agent_router::QuotaPlanner;
use yukioshi_agent_store::FileStore;
use yukioshi_agent_supervisor::{Supervisor, find_program};
use yukioshi_agent_transport::{Endpoint, Server, serve_checked};

use crate::{
    idle::Idle,
    installed::Installed,
    log::{self, Log},
    mask::{Masker, MaskingStore},
    options::{Options, Program},
    signals::Signals,
    terminals::Terminals,
};

/// How often it is checked whether the backend is still needed.
const LOOK: Duration = Duration::from_millis(200);

/// All agents the backend can drive. `scratch` is a folder for processes that belong to no
/// project.
fn adapters(
    spawner: &Arc<dyn Spawner>,
    scratch: &Path,
    programs: &[Program],
) -> Vec<Arc<dyn Adapter>> {
    let (claude, codex, agy, opencode) =
        (spawner.clone(), spawner.clone(), spawner.clone(), spawner.clone());
    let scratch = scratch.to_path_buf();
    vec![
        Installed::adapter(
            AgentKind::Claude,
            "claude",
            chosen(programs, AgentKind::Claude),
            move |program| Arc::new(ClaudeAdapter::new(claude.clone(), program, scratch.clone())),
        ),
        Installed::adapter(
            AgentKind::Codex,
            "codex",
            chosen(programs, AgentKind::Codex),
            move |program| Arc::new(CodexAdapter::new(codex.clone(), program)),
        ),
        Installed::adapter(
            AgentKind::Antigravity,
            "agy",
            chosen(programs, AgentKind::Antigravity),
            move |program| {
                let launch = Launch::antigravity(program, Vec::new());
                Arc::new(AcpAdapter::new(launch, agy.clone()))
            },
        ),
        Installed::adapter(
            AgentKind::Opencode,
            "opencode",
            chosen(programs, AgentKind::Opencode),
            move |program| {
                let launch = Launch::opencode(program, Vec::new());
                Arc::new(AcpAdapter::new(launch, opencode.clone()))
            },
        ),
    ]
}

fn chosen(programs: &[Program], agent: AgentKind) -> Option<String> {
    programs.iter().find(|program| program.agent == agent).map(|program| program.program.clone())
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

pub async fn run(options: Options) -> Result<(), String> {
    let folder = options.data_dir.join("agents");
    let at = |what: &str, error: &dyn std::fmt::Display| format!("{what}: {error}");
    let masker = Arc::new(Masker::new()?);
    // Opening the store takes the lock: from here on this is the only backend of the folder.
    let store = FileStore::open(&folder).map_err(|e| at("cannot open the job store", &e))?;
    let log = Log::open(folder.join("agentd.log"), log::LIMIT, masker.clone())
        .map_err(|e| at("cannot open the log file", &e))?;
    tracing_subscriber::fmt().with_writer(log).with_ansi(false).init();
    // Found before the working folder changes.
    let program = std::env::current_exe();
    // So that no program or file is ever taken from a project.
    std::env::set_current_dir(&folder).map_err(|e| at("cannot enter the agents folder", &e))?;
    let supervisor = Supervisor::start(folder.join("processes"))
        .map_err(|e| at("cannot start the process supervisor", &e))?;
    let members = supervisor.membership();
    let supervisor: Arc<dyn Spawner> = Arc::new(supervisor);

    let terminals = Arc::new(Terminals::new(&folder.join("terminals"), program));
    let engine = Engine::open(Parts {
        store: Arc::new(MaskingStore::new(store, masker)),
        adapters: adapters(&supervisor, &folder.join("scratch"), &options.programs),
        planner: Arc::new(QuotaPlanner),
        terminals: Some(terminals.clone()),
        in_terminal: Some(terminals),
        clock: Arc::new(SystemClock),
        worktrees: options.data_dir.join("agent-worktrees"),
        git: find_program("git").ok(),
        known: Default::default(),
    })
    .await
    .map_err(|e| at("cannot load the jobs", &e))?;
    engine.keep_time();

    let mut signals = Signals::listen().map_err(|e| at("cannot listen for signals", &e))?;
    let endpoint = if options.stdio { Endpoint::Stdio } else { socket(&folder) };
    let server = match serve_checked(endpoint, engine.clone(), members).await {
        Ok(server) => server,
        Err(error) => {
            // The jobs were resumed already.
            engine.shutdown().await;
            return Err(at("cannot listen", &error));
        }
    };
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "ready");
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
