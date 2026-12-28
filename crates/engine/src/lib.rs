//! Runs the jobs of the agent backend and answers the calls of its clients.

mod approvals;
mod clock;
mod endpoint;
mod family;
mod history;
mod journal;
mod limits;
mod memory;
mod params;
mod policy;
mod session;
mod subscribe;
mod sweep_guard;
mod table;
mod text;
mod usage_watch;
mod worktree;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::sync::{oneshot, watch};
use yukioshi_agent_protocol::*;
use yukioshi_agent_router::quota_left;

pub use clock::{Clock, SystemClock};
pub use table::MAX_RUNNING;

use table::{Call, Table, TerminalClaim};

/// How often the running engine looks at its deadlines.
const TICK: Duration = Duration::from_secs(1);
/// How long closing all sessions may take at the end.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
/// Planning takes probes this old and looks again behind the caller's back.
const PROBE_AGE: Millis = 60_000;
const PROBE_KEEP: Millis = 60 * 60_000;
/// How long planning waits for a usage number, since the caller of `job.start` waits too.
const PLAN_WAIT: Duration = Duration::from_secs(3);
const USAGE_AGE: Millis = 5 * 60_000;
/// How long a usage check may take in the background or for `usage.get`.
const USAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether a usage report stamped at `fetched` is still fresh at `now`. A stamp after `now` means
/// the clock went back: such a report is not fresh, or it would be trusted until the clock
/// catches up with it.
fn usage_is_fresh(now: Millis, fetched: Millis) -> bool {
    now.checked_sub(fetched).is_some_and(|age| age < USAGE_AGE)
}

/// What the engine is made of.
pub struct Parts {
    pub store: Arc<dyn Store>,
    pub adapters: Vec<Arc<dyn Adapter>>,
    pub planner: Arc<dyn Planner>,
    /// Answers `terminal.*`.
    pub terminals: Option<Arc<dyn Handler>>,
    /// Says which agent sessions a running terminal has open.
    pub in_terminal: Option<Arc<dyn InTerminal>>,
    pub clock: Arc<dyn Clock>,
    /// Where job worktrees are made. Must be outside every folder that sandboxes hide.
    pub worktrees: PathBuf,
    /// Jobs that run at the same time. The rest wait in the queue. At least 1.
    pub max_running: usize,
    /// The git program, looked up in the user's PATH.
    pub git: Option<PathBuf>,
    pub known: Known,
    /// The least isolation of every job: Docker while the user's VM runs every job, so that the job
    /// records say what they really run in.
    pub isolation_floor: Isolation,
}

/// Tells whether a running terminal has an agent session open. The engine does not use such a
/// session: two programs on one session would damage its history.
#[async_trait]
pub trait InTerminal: Send + Sync {
    async fn holds(&self, session: &str) -> Result<bool, RpcError>;
}

type UsageOutcome = Option<Result<UsageReport, String>>;
type UsageWatch = watch::Receiver<UsageOutcome>;

/// What was last heard about the agents.
#[derive(Default)]
pub struct Known {
    agents: Mutex<Option<(Millis, Vec<AgentInfo>)>>,
    usage: Mutex<HashMap<AgentKind, UsageReport>>,
    in_flight_usage: Mutex<HashMap<AgentKind, UsageWatch>>,
    /// The open `usage.watch` windows, and the readings that the running agents report.
    pub(crate) watch: Arc<usage_watch::UsageWatch>,
}

impl Parts {
    fn adapter(&self, kind: AgentKind) -> Option<Arc<dyn Adapter>> {
        self.adapters.iter().find(|adapter| adapter.kind() == kind).cloned()
    }

    /// The quota left of an agent for a model, from the last report it sent.
    fn left_of(
        &self,
        kind: AgentKind,
        model: Option<&str>,
        now: Millis,
    ) -> Option<(f32, Option<Millis>)> {
        let usage = self.known.usage.lock().ok()?;
        quota_left(usage.get(&kind), model, now)
    }

    fn remember_usage(&self, report: UsageReport) {
        if let Ok(mut usage) = self.known.usage.lock() {
            usage.insert(report.agent, report);
        }
    }
}

/// What is shown for an agent whose quota could not be read: no numbers, and the reason.
fn unread(kind: AgentKind, now: Millis, reason: String) -> UsageReport {
    UsageReport {
        agent: kind,
        windows: Vec::new(),
        fetched: now,
        source: "none".into(),
        note: Some(format!("not read: {reason}")),
    }
}

pub struct Engine {
    parts: Arc<Parts>,
    table: Table,
    /// Itself, for work that goes on after a call.
    this: Weak<Engine>,
    /// The safety settings that `hello` reports and `settings.apply` changes. Until they are given,
    /// `hello` reports none and `settings.apply` is refused.
    safety: OnceLock<Arc<dyn SafetyControl>>,
    /// Held from the change to the reply, so that a second change waits for the first one's
    /// table pass and sees its settings, not the ones before it.
    settings_lock: tokio::sync::Mutex<()>,
    /// Every accepted settings change, sent to the clients that watch them (`settings.watch`).
    settings_changes: tokio::sync::broadcast::Sender<Value>,
    /// Every accepted pause or resume of the job queue, sent to `jobs.watch_queue` watchers.
    queue_changes: tokio::sync::broadcast::Sender<Value>,
    /// Serialises pause and resume, so that each change is announced once and in order.
    queue_lock: tokio::sync::Mutex<()>,
    /// The open `usage.watch` windows, and the last usage read for them.
    usage_watch: Arc<usage_watch::UsageWatch>,
}

impl Engine {
    /// Loads the jobs and resumes the unfinished ones.
    pub async fn open(parts: Parts) -> Result<Arc<Self>, StoreError> {
        let parts = Arc::new(parts);
        let usage_watch = parts.known.watch.clone();
        let store = parts.store.clone();
        match tokio::task::spawn_blocking(move || store.usage_notices()).await {
            Ok(Ok(keys)) => usage_watch.restore(keys),
            Ok(Err(error)) => tracing::warn!(%error, "cannot read the usage notices sent before"),
            Err(error) => tracing::warn!(%error, "cannot read the usage notices sent before"),
        }
        let store = parts.store.clone();
        match tokio::task::spawn_blocking(move || store.usage_costs()).await {
            Ok(Ok(costs)) => usage_watch.restore_costs(costs),
            Ok(Err(error)) => tracing::warn!(%error, "cannot read the job costs kept before"),
            Err(error) => tracing::warn!(%error, "cannot read the job costs kept before"),
        }
        // Opened last: the table starts the unfinished jobs at once, and nothing may be awaited after.
        let table = Table::open(parts.clone()).await?;
        Ok(Arc::new_cyclic(|this| Self {
            parts,
            table,
            this: this.clone(),
            safety: OnceLock::new(),
            settings_lock: tokio::sync::Mutex::new(()),
            settings_changes: tokio::sync::broadcast::channel(64).0,
            queue_changes: tokio::sync::broadcast::channel(64).0,
            queue_lock: tokio::sync::Mutex::new(()),
            usage_watch,
        }))
    }

    /// Gives the engine the safety settings: the program that starts the backend calls this once.
    pub fn set_safety(&self, control: Arc<dyn SafetyControl>) -> Result<(), String> {
        self.safety.set(control).map_err(|_| "the safety settings are already set".to_owned())
    }

    /// The number of jobs that run at once. The safety settings change it.
    pub fn job_limit(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        self.table.limit()
    }

    /// Puts the user's safety settings in force. Only the user's own client may do this. A process
    /// that an agent started, a job's agent included, is refused whatever the settings say. A job's
    /// endpoint never reaches this method at all: it answers the job tools only.
    async fn apply_settings(&self, peer: &Peer, params: Value) -> Result<Value, RpcError> {
        if peer.is_agent_child {
            let text = "an agent may not change the safety settings";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        }
        let Some(control) = self.safety.get() else {
            let text = "the safety settings cannot be changed in this backend";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        };
        let next: Safety = params::read(params)?;
        // The check and the change run under one lock, so no other change lands between them.
        let _settings = self.settings_lock.lock().await;
        let now = control.current();
        if next.revision != now.revision {
            // Fail closed: a missing or old revision changes nothing and gets the present settings back.
            let message = "the settings changed since they were read: read them again and retry";
            let data = serde_json::json!({ "settings": now, "revision": now.revision });
            return Err(RpcError {
                code: RpcError::REVISION_STALE,
                message: message.into(),
                data: Some(data),
            });
        }
        let stricter =
            control.apply(&next).map_err(|text| RpcError::new(RpcError::INVALID_PARAMS, text))?;
        // A looser change still wakes the queue: a raised job limit starts the waiting jobs now.
        let pass: fn(oneshot::Sender<()>) -> Call =
            if stricter { Call::Tightened } else { Call::Relaxed };
        self.table.ask(pass).await?;
        let now = control.current();
        let change = serde_json::json!({ "settings": now, "revision": now.revision });
        // Nobody watching is no failure: the change stands either way.
        let _ = self.settings_changes.send(change);
        params::value(now)
    }

    /// Answers `settings.watch` with the present settings, then sends every accepted change.
    fn watch_settings(&self, peer: &Peer) -> Result<Reply, RpcError> {
        if peer.is_agent_child {
            let text = "an agent may not watch the safety settings";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        }
        let Some(control) = self.safety.get() else {
            let text = "the safety settings cannot be changed in this backend";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        };
        let mut changes = self.settings_changes.subscribe();
        let (out, incoming) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            // Ends when the client hangs up. A client that falls too far behind is not cut off:
            // it gets one event that says to read the settings again, and keeps watching.
            loop {
                let change = match changes.recv().await {
                    Ok(change) => change,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        serde_json::json!({ "read_again": true })
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if out.send(change).await.is_err() {
                    break;
                }
            }
        });
        let now = control.current();
        let first = serde_json::json!({ "settings": now, "revision": now.revision });
        Ok(Reply::Stream(first, incoming))
    }

    /// Changes the title of a job and nothing else. Only the user's own client may do this, as for
    /// the pause. The title is trimmed and must be non-empty and not too long.
    async fn rename_job(&self, peer: &Peer, params: Value) -> Result<Value, RpcError> {
        if peer.is_agent_child {
            let text = "an agent may not rename a job";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        }
        let p: params::Rename = params::read(params)?;
        let title = params::check_title(&p.title)?;
        let info = self.table.ask(|reply| Call::Rename(p.job, title, reply)).await??;
        params::value(info)
    }

    /// Pauses or resumes the job queue. Only the user's own client may do this; the change is
    /// saved before it takes effect, and every watcher hears of it.
    async fn set_queue_paused(&self, peer: &Peer, paused: bool) -> Result<Value, RpcError> {
        if peer.is_agent_child {
            let text = "an agent may not pause or resume the job queue";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        }
        let _queue = self.queue_lock.lock().await;
        let now = self.table.set_queue_paused(paused).await?;
        // Nobody watching is no failure: the change stands either way.
        let _ = self.queue_changes.send(serde_json::json!({ "queue_paused": now }));
        Ok(serde_json::json!({ "queue_paused": now }))
    }

    /// Answers `jobs.watch_queue` with the present state, then sends every accepted change.
    fn watch_queue(&self, peer: &Peer) -> Result<Reply, RpcError> {
        if peer.is_agent_child {
            let text = "an agent may not watch the job queue";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        }
        let mut changes = self.queue_changes.subscribe();
        let (out, incoming) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            // Same as settings.watch: a watcher that falls behind is told to read again.
            loop {
                let change = match changes.recv().await {
                    Ok(change) => change,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        serde_json::json!({ "read_again": true })
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if out.send(change).await.is_err() {
                    break;
                }
            }
        });
        let first = serde_json::json!({ "queue_paused": self.table.queue_paused() });
        Ok(Reply::Stream(first, incoming))
    }

    /// Turns on the job tools: child jobs that a job's agent starts through its endpoint, one
    /// endpoint folder per job under `root`. Jobs that ask for them get them from then on.
    pub async fn enable_job_tools(
        &self,
        root: PathBuf,
        program: PathBuf,
        limits: yukioshi_agent_jobtools::guard::Limits,
    ) -> Result<(), String> {
        let family = family::Family::new(root, program, self.table.clone(), limits)?;
        self.table
            .ask(|reply| Call::AttachFamily(Arc::new(family), reply))
            .await
            .map_err(|error| error.message)
    }

    /// The secret a job's agent calls the job tools with, if the job has them.
    pub async fn job_tools_secret(&self, job: JobId) -> Result<Option<String>, RpcError> {
        self.table.ask(|reply| Call::ToolsSecret(job, reply)).await
    }

    /// Looks at all deadlines once.
    pub async fn tick(&self) {
        // Fails only during shutdown, when nothing is due any more.
        let _ = self.table.ask(Call::Tick).await;
        // A job that starts is read at once without a window: the poller starts for its agent.
        self.start_usage_poller();
    }

    /// Ticks until the engine is dropped. No agent program is started here: an agent is started
    /// only for a job, a session list, a usage read or a status of that agent.
    pub fn keep_time(self: &Arc<Self>) {
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(TICK);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let Some(engine) = engine.upgrade() else { return };
                engine.tick().await;
            }
        });
    }

    /// True while a job needs the backend to stay.
    pub fn busy(&self) -> watch::Receiver<bool> {
        self.table.busy.clone()
    }

    /// True once `server.finish` was called and no turn is running any more.
    pub fn drained(&self) -> watch::Receiver<bool> {
        self.table.drained.clone()
    }

    /// Ends all sessions and writes what is left. Jobs keep their state and resume next time.
    pub async fn shutdown(&self) {
        let closing = self.table.ask(Call::Shutdown).await.unwrap_or_default();
        let sessions = async {
            for session in closing {
                let _ = session.await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, sessions).await.is_err() {
            tracing::warn!("some agent sessions did not end in time");
        }
        // Their own time, so that shared processes end also when a session hangs.
        let adapters = async {
            for adapter in &self.parts.adapters {
                adapter.shutdown().await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, adapters).await.is_err() {
            tracing::warn!("some agents did not end in time");
        }
        // The last words of the sessions are still held back for a next event: none comes now.
        if let Err(error) = self.table.journal().release_held().await {
            tracing::error!(%error, "cannot write the last text of the agents");
        }
        self.table.journal().flush().await;
    }

    async fn agents(&self, max_age: Millis) -> Vec<AgentInfo> {
        let now = self.parts.clock.now();
        if let Ok(known) = self.parts.known.agents.lock()
            && let Some((at, agents)) = known.as_ref()
            && now.saturating_sub(*at) < max_age
        {
            return agents.clone();
        }
        let probes: Vec<_> = self
            .parts
            .adapters
            .iter()
            .map(|adapter| {
                let adapter = adapter.clone();
                tokio::spawn(async move { probe(&*adapter).await })
            })
            .collect();
        let mut agents = Vec::new();
        for probe in probes {
            agents.extend(probe.await.ok());
        }
        if let Ok(mut known) = self.parts.known.agents.lock() {
            *known = Some((now, agents.clone()));
        }
        agents
    }

    async fn usage(
        &self,
        only: Option<AgentKind>,
        fresh: bool,
        wait: Duration,
    ) -> Result<Vec<UsageReport>, RpcError> {
        let now = self.parts.clock.now();
        let recent = |report: &UsageReport| usage_is_fresh(now, report.fetched);
        // All at once: one agent that does not answer must not add to the others.
        let reads: Vec<_> = self
            .parts
            .adapters
            .iter()
            .filter(|adapter| only.is_none_or(|only| only == adapter.kind()))
            .map(|adapter| {
                let kind = adapter.kind();
                let cached = self.parts.known.usage.lock().ok().and_then(|u| u.get(&kind).cloned());
                let known = cached.clone().filter(|report| !fresh && recent(report));
                let read = match known {
                    Some(report) => tokio::spawn(async move { Ok(report) }),
                    None => {
                        let mut rx = self.start_or_join_usage(adapter);
                        tokio::spawn(async move {
                            match tokio::time::timeout(wait, rx.wait_for(Option::is_some)).await {
                                Ok(Ok(outcome)) => match outcome.as_ref() {
                                    Some(Ok(report)) => Ok(report.clone()),
                                    Some(Err(reason)) => Err(reason.clone()),
                                    None => Err("usage check ended without a result".to_string()),
                                },
                                Ok(Err(_)) => Err("usage check stopped".to_string()),
                                Err(_) => Err(AgentError::Timeout(wait).to_string()),
                            }
                        })
                    }
                };
                (kind, cached, read)
            })
            .collect();
        let mut reports = Vec::new();
        for (kind, cached, read) in reads {
            match read.await {
                Ok(Ok(report)) => reports.push(report),
                Ok(Err(reason)) if only.is_some() => {
                    return Err(RpcError::new(RpcError::INTERNAL, reason));
                }
                // An old number says more than none. Its age is in the report.
                Ok(Err(reason)) => {
                    reports.push(cached.unwrap_or_else(|| unread(kind, now, reason)));
                }
                Err(stopped) => {
                    reports.push(cached.unwrap_or_else(|| unread(kind, now, stopped.to_string())));
                }
            }
        }
        Ok(reports)
    }

    fn start_or_join_usage(&self, adapter: &Arc<dyn Adapter>) -> UsageWatch {
        let kind = adapter.kind();
        let mut in_flight = self
            .parts
            .known
            .in_flight_usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A check that crashed leaves a closed channel behind, and the next caller starts a new one.
        if let Some(rx) = in_flight.get(&kind).filter(|rx| rx.has_changed().is_ok()) {
            return rx.clone();
        }
        let (tx, rx) = watch::channel(None);
        in_flight.insert(kind, rx.clone());
        let parts = self.parts.clone();
        let adapter = adapter.clone();
        tokio::spawn(async move {
            let outcome = match tokio::time::timeout(USAGE_TIMEOUT, adapter.usage()).await {
                Ok(Ok(report)) => {
                    parts.remember_usage(report.clone());
                    Ok(report)
                }
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err(AgentError::Timeout(USAGE_TIMEOUT).to_string()),
            };
            parts
                .known
                .in_flight_usage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&kind);
            let _ = tx.send(Some(outcome));
        });
        rx
    }

    async fn plan(&self, request: &PlanRequest) -> Result<Plan, RpcError> {
        let now = self.parts.clock.now();
        let known = self.parts.known.agents.lock().ok().and_then(|known| known.clone());
        let agents = match known {
            Some((at, agents)) if now.saturating_sub(at) < PROBE_KEEP => {
                if now.saturating_sub(at) >= PROBE_AGE
                    && let Some(engine) = self.this.upgrade()
                {
                    tokio::spawn(async move { engine.agents(0).await });
                }
                agents
            }
            _ => self.agents(0).await,
        };
        let usage = self.usage(None, false, PLAN_WAIT).await?;
        self.parts
            .planner
            .plan(request, &agents, &usage, self.parts.clock.now())
            .map_err(|message| RpcError::new(RpcError::WRONG_STATE, message))
    }

    async fn start(&self, mut spec: JobSpec) -> Result<JobInfo, RpcError> {
        params::check_spec(&spec)?;
        spec.cwd = memory::folder_key(&spec.cwd);
        if let Some(client) = spec.client_id.clone()
            && let Some(job) =
                self.table.ask(|reply| Call::ByClientId(spec.cwd.clone(), client, reply)).await?
        {
            return Ok(job);
        }
        let agent = match params::named(spec.agent) {
            Some(agent) => agent,
            None => {
                let request = PlanRequest {
                    model: spec.model.clone(),
                    prompt: Some(spec.prompt.clone()),
                    output_schema: spec.output_schema.is_some(),
                    allow_all: spec.policy.access == yukioshi_agent_protocol::Access::Full,
                    reserve: spec.reserve_percent.map_or_else(Default::default, |reserve| {
                        [
                            AgentKind::Claude,
                            AgentKind::Codex,
                            AgentKind::Antigravity,
                            AgentKind::Opencode,
                        ]
                        .into_iter()
                        .map(|kind| (kind, reserve))
                        .collect()
                    }),
                    ..PlanRequest::default()
                };
                let plan = self.plan(&request).await?;
                spec.model = spec.model.or(plan.model);
                spec.effort = spec.effort.or(plan.effort);
                plan.agent
            }
        };
        if self.parts.adapter(agent).is_none() {
            let message = format!("{agent:?} is not installed");
            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
        }
        if let SessionChoice::Pick(id) = &spec.session {
            self.refuse_if_in_use(agent, &spec.cwd, id).await?;
        }
        self.table.ask(|reply| Call::Start(Box::new((spec, agent, None)), reply)).await?
    }

    /// A picked session that changed within the last minute may be open in the user's own agent.
    /// It is not resumed silently: the answer names the two ways to start instead.
    async fn refuse_if_in_use(
        &self,
        agent: AgentKind,
        folder: &Path,
        id: &str,
    ) -> Result<(), RpcError> {
        let Some(adapter) = self.parts.adapter(agent) else { return Ok(()) };
        match adapter.list_sessions(folder).await {
            Ok(sessions) if sessions.iter().any(|s| s.id == id && s.possibly_in_use) => {
                let message = format!(
                    "session {id} is possibly open elsewhere (it changed in the last minute). \
                     Say how to start: \"fork\" starts a new session from it and leaves it \
                     alone; \"take\" resumes it anyway."
                );
                Err(RpcError::new(RpcError::WRONG_STATE, message))
            }
            Ok(_) | Err(AgentError::Unsupported(_)) => Ok(()),
            Err(error) => Err(RpcError::new(RpcError::INTERNAL, error.to_string())),
        }
    }

    /// The sessions of a folder for one agent: the agent's own list when it has one, otherwise
    /// the sessions YukiOshi ran in the folder.
    async fn sessions(&self, agent: AgentKind, folder: PathBuf) -> Result<SessionList, RpcError> {
        if !folder.is_absolute() {
            return Err(RpcError::new(RpcError::INVALID_PARAMS, "the folder must be a full path"));
        }
        let folder = memory::folder_key(&folder);
        let adapter = self.parts.adapter(agent).ok_or_else(|| {
            RpcError::new(RpcError::INVALID_PARAMS, format!("{agent:?} is not installed"))
        })?;
        match adapter.list_sessions(&folder).await {
            Ok(sessions) => Ok(SessionList { agent_lists: true, sessions }),
            Err(AgentError::Unsupported(_)) => {
                let own = self.table.ask(|reply| Call::Sessions(agent, folder, reply)).await?;
                let sessions = own
                    .into_iter()
                    .map(|entry| SessionSummary {
                        id: entry.session,
                        title: None,
                        updated: Some(entry.created),
                        possibly_in_use: false,
                    })
                    .collect();
                Ok(SessionList { agent_lists: false, sessions })
            }
            Err(error) => Err(RpcError::new(RpcError::INTERNAL, error.to_string())),
        }
    }

    /// The command that continues a job's session in the user's terminal. Only a job that has ended
    /// may be opened: until then its agent may still hold the session.
    async fn resume_command(&self, id: String) -> Result<ResumeCommand, RpcError> {
        let info = self.job(id).await?;
        let ended = matches!(
            info.state,
            JobState::Idle | JobState::Done | JobState::Failed | JobState::Stopped
        );
        if !ended {
            let message = format!("job {} has not ended yet, so it cannot be opened", info.id);
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        }
        let Some(session) = info.native_session_id.as_deref() else {
            let message = format!("job {} has no agent session to resume yet", info.id);
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        };
        let args = resume_args(info.agent, session)
            .map_err(|reason| RpcError::new(RpcError::INVALID_PARAMS, reason))?;
        Ok(ResumeCommand { args, cwd: info.worktree.unwrap_or(info.cwd) })
    }

    /// `terminal.open` with a job opens that job's session: the engine says where and what.
    /// The claim it returns keeps the job from a send or a resume until the caller has opened the
    /// terminal (or has failed to).
    async fn open_job_terminal(
        &self,
        mut params: Value,
    ) -> Result<(Value, Option<TerminalClaim>), RpcError> {
        let Some(fields) = params.as_object_mut() else { return Ok((params, None)) };
        if fields.contains_key("resume") {
            let message = "give the job, not a session";
            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
        }
        let Some(job) = fields.remove("job") else { return Ok((params, None)) };
        // A job's terminal takes the job's own level; a client may not choose a wider one for it.
        if fields.contains_key("access") || fields.contains_key("network") {
            let message = "a job's terminal takes the job's level: give the job only";
            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
        }
        let job: String = params::read(job)?;
        self.refuse_in_terminal(&job).await?;
        let taken = self.table.ask(|reply| Call::HandOver(job, reply)).await??;
        if let Some(closing) = taken.closing {
            let _ = closing.await;
        }
        let policy = taken.policy;
        let claim = taken.claim;
        let info = taken.info;
        let folder = match (&info.worktree, &self.parts.git) {
            (Some(tree), Some(git)) => worktree::prepare(git, &info.cwd, tree)
                .await
                .map_err(|reason| RpcError::new(RpcError::WRONG_STATE, reason))?,
            _ => info.cwd,
        };
        fields.insert("agent".into(), params::value(info.agent)?);
        fields.insert("cwd".into(), params::value(folder)?);
        fields.insert("resume".into(), params::value(info.native_session_id)?);
        fields.insert("access".into(), params::value(policy.access)?);
        fields.insert("network".into(), params::value(policy.network)?);
        Ok((params, Some(claim)))
    }

    /// Refuses a job whose agent session a terminal has open: two programs on one session would
    /// damage its history.
    async fn refuse_in_terminal(&self, job: &str) -> Result<(), RpcError> {
        let Some(terminals) = &self.parts.in_terminal else { return Ok(()) };
        let info = self.job(job.to_string()).await?;
        let Some(session) = info.native_session_id else { return Ok(()) };
        if terminals.holds(&session).await? {
            let message = "this job is open in a terminal; end the agent there first";
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        }
        Ok(())
    }

    async fn jobs(&self, ids: Vec<JobId>) -> Result<Vec<JobInfo>, RpcError> {
        self.table.ask(|reply| Call::Get(ids, reply)).await?
    }

    async fn job(&self, id: String) -> Result<JobInfo, RpcError> {
        let jobs = self.jobs(vec![id]).await?;
        jobs.into_iter()
            .next()
            .ok_or_else(|| RpcError::new(RpcError::NOT_FOUND, "there is no such job"))
    }

    /// Returns when one of the jobs needs an answer, is idle or has ended, or when the time is up.
    async fn wait(
        &self,
        ids: Vec<JobId>,
        limit: Option<u64>,
        states: Vec<JobState>,
    ) -> Result<Vec<JobInfo>, RpcError> {
        // Subscribed before the first look, so that no change slips in between.
        let mut changed = self.table.changed.clone();
        let settled = async {
            loop {
                changed.borrow_and_update();
                let jobs = self.jobs(ids.clone()).await?;
                // A job that has ended is returned too, so that a named state it never reaches
                // does not hold the call up.
                let settled = |job: &JobInfo| {
                    job.state.is_final()
                        || if states.is_empty() {
                            matches!(job.state, JobState::Waiting | JobState::Idle)
                        } else {
                            states.contains(&job.state)
                        }
                };
                if jobs.iter().any(settled) {
                    return Ok(jobs);
                }
                if changed.changed().await.is_err() {
                    return Ok(jobs);
                }
            }
        };
        match limit {
            None => settled.await,
            Some(seconds) => {
                match tokio::time::timeout(Duration::from_secs(seconds), settled).await {
                    Ok(jobs) => jobs,
                    Err(_) => self.jobs(ids).await,
                }
            }
        }
    }

    async fn result(&self, id: String) -> Result<JobResult, RpcError> {
        let info = self.job(id).await?;
        let history = history::History::read(self.table.journal(), &info.id)
            .await
            .map_err(|error| RpcError::new(RpcError::INTERNAL, error.to_string()))?;
        Ok(history.result(&info))
    }
}

async fn probe(adapter: &dyn Adapter) -> AgentInfo {
    let probed = tokio::time::timeout(limits::PROBE_TIMEOUT, adapter.probe()).await;
    probed.unwrap_or(Err(AgentError::Timeout(limits::PROBE_TIMEOUT))).unwrap_or_else(|error| {
        AgentInfo {
            kind: adapter.kind(),
            program: None,
            version: None,
            models: Vec::new(),
            abilities: Abilities::default(),
            problem: Some(error.to_string()),
        }
    })
}

/// Calls that start work or decide for the user. A process of an agent may only look.
const FOR_THE_USER: [&str; 12] = [
    "session.list",
    "job.start",
    "job.send",
    "job.answer",
    "job.interrupt",
    "job.stop",
    "job.resume",
    "terminal.open",
    "terminal.attach",
    "terminal.read",
    "terminal.input",
    "server.finish",
];

#[async_trait]
impl Handler for Engine {
    fn hello_extras(&self) -> Map<String, Value> {
        let mut facts = match self.safety.get() {
            Some(control) => {
                let mut facts = control.current().for_hello(control.keep_running());
                facts.extend(control.start_facts());
                facts
            }
            None => Map::new(),
        };
        facts.insert("queue_paused".into(), Value::Bool(self.table.queue_paused()));
        facts
    }

    async fn call(&self, peer: &Peer, method: &str, params: Value) -> Result<Reply, RpcError> {
        if method == "settings.apply" {
            return self.apply_settings(peer, params).await.map(Reply::Value);
        }
        if method == "settings.watch" {
            return self.watch_settings(peer);
        }
        if method == "jobs.pause" || method == "jobs.resume_queue" {
            let paused = method == "jobs.pause";
            return self.set_queue_paused(peer, paused).await.map(Reply::Value);
        }
        if method == "job.rename" {
            return self.rename_job(peer, params).await.map(Reply::Value);
        }
        if method == "jobs.watch_queue" {
            return self.watch_queue(peer);
        }
        if method == "usage.watch" {
            return self.watch_usage(peer, params).await;
        }
        if peer.is_agent_child
            && (FOR_THE_USER.contains(&method)
                || matches!(method, "terminal.resize" | "terminal.close"))
        {
            let message = format!("an agent may not call {method}");
            return Err(RpcError::new(RpcError::NOT_ALLOWED, message));
        }
        if method.starts_with("terminal.") {
            // A job's claim lasts until its terminal is open, or has failed to open.
            let (params, _claim) = match method {
                "terminal.open" => self.open_job_terminal(params).await?,
                _ => (params, None),
            };
            return match &self.parts.terminals {
                Some(terminals) => terminals.call(peer, method, params).await,
                None => Err(params::unknown(method)),
            };
        }
        let value = match method {
            "agents.list" => params::value(self.agents(0).await)?,
            "job.start" => params::value(self.start(params::read(params)?).await?)?,
            "job.send" => {
                let p: params::Send = params::read(params)?;
                params::check_text(&p.text)?;
                self.refuse_in_terminal(&p.job).await?;
                let id = p.job.clone();
                let call = |reply| Call::Send(p.job, p.text, p.mode, p.policy, p.widen, reply);
                let sent = self.table.ask(call).await??;
                match p.wait {
                    None => params::value(sent)?,
                    Some(seconds) => {
                        let waited = self.wait(vec![id], Some(seconds), Vec::new()).await?;
                        params::value(waited.into_iter().next().unwrap_or(sent))?
                    }
                }
            }
            "job.answer" => {
                let p: params::Reply = params::read(params)?;
                let call = |reply| Call::Answer(p.job, p.request, p.answer, reply);
                params::value(self.table.ask(call).await??)?
            }
            "job.interrupt" | "job.stop" => {
                let p: params::Job = params::read(params)?;
                let call = |reply| match method {
                    "job.interrupt" => Call::Interrupt(p.job, reply),
                    _ => Call::Stop(p.job, reply),
                };
                params::value(self.table.ask(call).await??)?
            }
            "job.resume" => {
                let p: params::Resume = params::read(params)?;
                self.refuse_in_terminal(&p.job).await?;
                let call = |reply| Call::Resume(p.job, p.policy, p.widen, reply);
                params::value(self.table.ask(call).await??)?
            }
            "job.get" => params::value(self.job(params::read::<params::Job>(params)?.job).await?)?,
            "job.resume_command" => {
                params::value(self.resume_command(params::read::<params::Job>(params)?.job).await?)?
            }
            "job.list" => {
                let p: params::List = params::read(params)?;
                params::value(self.table.ask(|reply| Call::List(p, reply)).await??)?
            }
            "session.list" => {
                let p: params::Sessions = params::read(params)?;
                params::value(self.sessions(p.agent, p.folder).await?)?
            }
            "job.result" => {
                params::value(self.result(params::read::<params::Job>(params)?.job).await?)?
            }
            "job.wait" => {
                let p: params::Wait = params::read(params)?;
                params::value(self.wait(p.jobs, p.seconds, p.states).await?)?
            }
            "usage.get" => {
                let p: params::Usage = params::read(params)?;
                let reports = self.usage(params::named(p.agent), p.fresh, USAGE_TIMEOUT).await?;
                // A read made for this call is news to the open watches too.
                if p.fresh {
                    self.absorb(reports.clone());
                }
                params::value(reports)?
            }
            "plan.preview" => params::value(self.plan(&params::read(params)?).await?)?,
            "handbook.search" => {
                let p: yukioshi_agent_handbook::SearchParams = params::read(params)?;
                let answer = yukioshi_agent_handbook::search(&p)
                    .map_err(|error| RpcError::new(RpcError::INVALID_PARAMS, error))?;
                params::value(answer)?
            }
            "handbook.get" => {
                let p: yukioshi_agent_handbook::GetParams = params::read(params)?;
                let record = yukioshi_agent_handbook::get(&p.id)
                    .map_err(|error| RpcError::new(RpcError::INTERNAL, error))?;
                match record {
                    Some(record) => params::value(record)?,
                    None => {
                        let message = format!("there is no handbook entry {}", p.id);
                        return Err(RpcError::new(RpcError::NOT_FOUND, message));
                    }
                }
            }
            "events.subscribe" => {
                let p: params::Subscribe = params::read(params)?;
                let jobs = p.jobs.map(|jobs| jobs.into_iter().collect());
                let stream = subscribe::start(self.table.clone(), p.after, jobs).await?;
                let (seq, _) = self.table.heads().await?;
                return Ok(Reply::Stream(serde_json::json!({ "seq": seq }), stream));
            }
            "server.finish" => {
                self.table.ask(Call::Finish).await?;
                Value::Null
            }
            _ => return Err(params::unknown(method)),
        };
        Ok(Reply::Value(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_timeout_is_thirty_seconds_while_plan_wait_stays_three() {
        assert_eq!(USAGE_TIMEOUT, Duration::from_secs(30));
        assert_eq!(PLAN_WAIT, Duration::from_secs(3));
    }

    #[test]
    fn a_usage_report_stamped_after_the_clock_went_back_is_not_fresh() {
        let now = 10 * 24 * 60 * 60 * 1000;
        assert!(usage_is_fresh(now, now - USAGE_AGE + 1));
        assert!(!usage_is_fresh(now, now - USAGE_AGE));
        assert!(!usage_is_fresh(now, now + 3 * 24 * 60 * 60 * 1000));
    }
}
