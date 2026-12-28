//! Interfaces between the crates of the backend.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};

use crate::data::*;

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("{0} is not installed")]
    NotInstalled(String),
    #[error("not signed in: {0}")]
    SignedOut(String),
    #[error("the usage limit is reached")]
    Limit { resets_at: Option<Millis> },
    #[error("the agent ended: {0}")]
    Exited(String),
    #[error("unexpected message from the agent: {0}")]
    Protocol(String),
    #[error("this agent does not support {0}")]
    Unsupported(&'static str),
    /// The agent no longer keeps the session the job asked to continue.
    #[error("the agent has no session {0} any more; start again with a fresh session")]
    SessionGone(String),
    #[error("no reply within {0:?}")]
    Timeout(Duration),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// One external agent program. Implemented by the crates `codex`, `claude` and `acp`.
#[async_trait]
pub trait Adapter: Send + Sync {
    fn kind(&self) -> AgentKind;

    /// Looks up program, version and models. Must be quick and must not cost quota.
    async fn probe(&self) -> Result<AgentInfo, AgentError>;

    /// Opens or resumes a session. Its events go to `events` until the session is closed; when the
    /// receiver is slow, the adapter waits instead of collecting them in memory.
    async fn open(
        &self,
        spec: SessionSpec,
        events: mpsc::Sender<AdapterEvent>,
    ) -> Result<Box<dyn Session>, AgentError>;

    /// Reads the remaining quota without spending any.
    async fn usage(&self) -> Result<UsageReport, AgentError>;

    /// Ends shared processes.
    async fn shutdown(&self);
    /// Lists the agent's own sessions of one folder, newest first. Only through an interface that
    /// the agent offers; an agent without one refuses with `Unsupported`.
    async fn list_sessions(&self, _folder: &Path) -> Result<Vec<SessionSummary>, AgentError> {
        Err(AgentError::Unsupported("listing sessions"))
    }
}

#[async_trait]
pub trait Session: Send + Sync {
    fn native_session_id(&self) -> Option<String>;
    async fn send(&self, text: &str, mode: SendMode) -> Result<(), AgentError>;
    async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), AgentError>;
    /// Ends the running turn and keeps the session.
    async fn interrupt(&self) -> Result<(), AgentError>;
    async fn close(&self, grace: Duration) -> Result<(), AgentError>;
}

/// How a session that names an agent session id is resumed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResumeAs {
    /// Resume the session. When it may be in use elsewhere, the agent forks it instead.
    #[default]
    Plain,
    /// Always a new session that starts from the named one.
    Fork,
    /// Resume the named session even when it may be in use elsewhere (the user chose that).
    TakeOver,
}

#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub policy: Policy,
    pub output_schema: Option<Value>,
    /// The agent's own session id to continue.
    pub resume: Option<String>,
    /// How the named session is resumed. Only the default applies when `resume` is `None`.
    pub resume_as: ResumeAs,
    /// Added to the agent's own instructions.
    pub instructions: Option<String>,
    /// The job tools of this job, when the job has them.
    pub job_tools: Option<JobToolsPlan>,
    /// Which isolation the job runs in: `Docker` only when the job asked for it and the VM is on.
    pub isolation: Isolation,
}

/// What an agent needs to reach the job tools of its job. The secret goes to the agent only through
/// the route its adapter picks, never onto a command line.
#[derive(Clone)]
pub struct JobToolsPlan {
    /// The backend program, which serves the job tools with its `job-tools` subcommand.
    pub program: PathBuf,
    /// The job's own endpoint, which only this job's server may reach.
    pub endpoint: PathBuf,
    /// The job's private endpoint folder, which holds the endpoint and the job's own tool
    /// configuration, and is removed when the job ends. Never the job's working folder.
    pub folder: PathBuf,
    pub secret: String,
    /// A child job keeps none of the user's own MCP servers.
    pub child: bool,
}

impl std::fmt::Debug for JobToolsPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobToolsPlan")
            .field("endpoint", &self.endpoint)
            .field("child", &self.child)
            .field("secret", &"hidden")
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct AdapterEvent {
    pub parent_tool: Option<String>,
    pub body: EventBody,
}

impl From<EventBody> for AdapterEvent {
    fn from(body: EventBody) -> Self {
        Self { parent_tool: None, body }
    }
}

/// Where the relay of a job tells the job about hosts that its program asked for and that were
/// refused. The refusals of one window become one notice, sent `HostNotes::PAUSE` after the first
/// of them. A job session gets the first notice, and at most two more when hosts that no earlier
/// notice named are refused later; other refusals are only in the relay's log.
#[derive(Clone)]
pub struct HostNotes {
    events: mpsc::Sender<AdapterEvent>,
    pause: Duration,
    state: Arc<Mutex<NoteState>>,
}

#[derive(Default)]
struct NoteState {
    /// The hosts refused in the open window, in order and without repeats.
    waiting: Vec<String>,
    /// Set while a window is open, from its first refusal until its notice is sent.
    open: bool,
    /// Every host that an earlier notice of this session named.
    told: Vec<String>,
    /// Notices sent so far in this session.
    sent: usize,
}

impl HostNotes {
    /// How long refusals are collected after the first one.
    pub const PAUSE: Duration = Duration::from_secs(3);
    /// Longest host name that is shown.
    const HOST_CHARS: usize = 253;
    /// Most host names kept for one notice. A burst beyond this is only logged.
    const KEEP: usize = 100;
    /// Most notices in one session: the first, and two more for hosts refused later.
    const NOTICES: usize = 3;
    /// Most host names listed in the notice; the others are counted.
    const LISTED: usize = 5;

    pub fn new(events: mpsc::Sender<AdapterEvent>) -> Self {
        Self::with_pause(events, Self::PAUSE)
    }

    /// Like `new`, with another pause. Tests use a short one.
    pub fn with_pause(events: mpsc::Sender<AdapterEvent>, pause: Duration) -> Self {
        Self { events, pause, state: Arc::default() }
    }

    /// Tells the job `text` as a warning, once however often it is called.
    pub fn warn_once(&self, text: &str) {
        let first = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let new = !state.told.iter().any(|told| told == text);
            if new {
                state.told.push(text.to_owned());
            }
            new
        };
        if first {
            let body = EventBody::Notice { level: Level::Warning, text: text.to_owned() };
            // A full or closed event channel drops the notice.
            let _ = self.events.try_send(body.into());
        }
    }

    /// Notes that the relay refused `host`. The name is shown without control characters and cut
    /// to a length limit. A name that is empty after that is not shown.
    pub fn refused_host(&self, host: &str) {
        let host: String =
            host.chars().filter(|c| !c.is_control()).take(Self::HOST_CHARS).collect();
        if host.is_empty() {
            return;
        }
        let first = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.sent >= Self::NOTICES
                || state.waiting.len() >= Self::KEEP
                || state.told.contains(&host)
                || state.waiting.contains(&host)
            {
                return;
            }
            state.waiting.push(host);
            !std::mem::replace(&mut state.open, true)
        };
        if !first {
            return;
        }
        let (events, pause, state) = (self.events.clone(), self.pause, self.state.clone());
        // A plain thread: the relay serves its connections on plain threads, not on the runtime.
        std::thread::spawn(move || {
            std::thread::sleep(pause);
            let hosts = {
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                let hosts = std::mem::take(&mut state.waiting);
                state.told.extend(hosts.iter().cloned());
                state.sent += 1;
                state.open = false;
                hosts
            };
            let body = EventBody::Notice { level: Level::Warning, text: notice_text(&hosts) };
            // A full or closed event channel drops the notice; the relay's own log still has the hosts.
            let _ = events.try_send(body.into());
        });
    }
}

/// The text of the one notice: the first names of the window, then how many more there are.
fn notice_text(hosts: &[String]) -> String {
    let mut list = hosts.iter().take(HostNotes::LISTED).cloned().collect::<Vec<_>>().join(", ");
    let more = hosts.len().saturating_sub(HostNotes::LISTED);
    if more > 0 {
        list.push_str(&format!(" and {more} more"));
    }
    format!(
        "the sandbox refused hosts that are not in the service list of the agent: {list}. To allow \
         a host, add its name to the allow_hosts setting"
    )
}

impl std::fmt::Debug for HostNotes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("HostNotes").finish_non_exhaustive()
    }
}

/// How a job is isolated. `Sandbox`: the agent sandbox, the default. `Docker`: the optional agent
/// VM (a container through the crate yukioshi-agent-vm). The order is the strength: the larger
/// value is the stricter one, so a child or a resumed job takes the larger of two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    #[default]
    Sandbox,
    Docker,
}

/// What the sandbox of one job lets its program reach: the agent, the access to the project, the
/// network, and the job's own endpoint for the job tools. Built from the job's policy.
#[derive(Debug, Clone)]
pub struct SandboxPlan {
    pub agent: AgentKind,
    pub access: Access,
    pub network: Network,
    /// Which isolation runs the job, from the job's own request (`isolation` of `job.start`).
    pub isolation: Isolation,
    /// The job's own endpoint folder, when the job has job tools.
    pub endpoint: Option<PathBuf>,
    /// Where refused hosts are told to the job. Not part of the plan's identity: a process that
    /// other jobs share keeps the notes of the job that started it.
    pub notes: Option<HostNotes>,
    /// The agent's settings were built with its own sandbox off (`AgentSandbox::OnlyOuter`). The
    /// start must then really put this process in the jail, with that decision still holding, or
    /// refuse. Part of the plan's identity: such a process is shared only with jobs of its kind.
    pub outer_required: bool,
}

impl PartialEq for SandboxPlan {
    fn eq(&self, other: &Self) -> bool {
        self.agent == other.agent
            && self.access == other.access
            && self.network == other.network
            && self.isolation == other.isolation
            && self.endpoint == other.endpoint
            && self.outer_required == other.outer_required
    }
}

impl Eq for SandboxPlan {}

impl SandboxPlan {
    /// The plan of a job from its policy and its job tools.
    pub fn of_job(
        agent: AgentKind,
        policy: &Policy,
        job_tools: Option<&JobToolsPlan>,
        isolation: Isolation,
    ) -> SandboxPlan {
        SandboxPlan {
            agent,
            access: policy.access,
            network: policy.network,
            isolation,
            endpoint: job_tools.map(|tools| tools.endpoint.clone()),
            notes: None,
            outer_required: false,
        }
    }
}

/// What an agent that brings a sandbox of its own does with it in a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentSandbox {
    /// The agent's own sandbox stays on, inside YukiOshi's.
    #[default]
    Keep,
    /// The agent's own sandbox cannot start here: only YukiOshi's protects the job. The agent's
    /// approval questions stay as they are.
    OnlyOuter,
}

/// What the job's record and its events say when the agent's own sandbox is off.
pub const ONLY_OUTER_NOTE: &str = "Only YukiOshi's sandbox protects this job: the agent's own sandbox cannot start inside it on this system, so it is off. The agent still asks for approval as before.";

/// Why a start is refused when the agent's own sandbox is off and no jail would hold the process.
pub const NOT_WRAPPED: &str = "the job is not started: the agent's own sandbox is off, and this start would not put it in YukiOshi's sandbox";

/// Starts child processes with piped stdin and stdout. Implemented by the crate `supervisor`, and
/// for tests by `testing::PlainSpawner`.
#[async_trait]
pub trait Spawner: Send + Sync {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError>;

    /// Starts a child for one job, in the sandbox of its plan. The supervisor enforces the plan;
    /// a spawner that runs nothing for real (a test double) may ignore it.
    async fn spawn_for(
        &self,
        spec: ProcessSpec,
        plan: &SandboxPlan,
    ) -> Result<ChildIo, AgentError> {
        // This start wraps nothing, so it must not take a process whose own sandbox is off.
        if plan.outer_required {
            return Err(AgentError::Exited(NOT_WRAPPED.into()));
        }
        self.spawn(spec).await
    }

    /// Asked before the settings of a job's agent are built: whether the agent's own sandbox stays
    /// on for a job of this plan in `cwd`. An error refuses the job. A spawner without an outer
    /// sandbox always answers `Keep`.
    async fn agent_sandbox(
        &self,
        _cwd: &Path,
        _plan: &SandboxPlan,
    ) -> Result<AgentSandbox, AgentError> {
        Ok(AgentSandbox::Keep)
    }

    /// Whether the children run in an outer sandbox whose relay limits their network to the
    /// `service` level. False unless the spawner says so. An agent that cannot limit its own
    /// network refuses `service` without it, and the codex agent turns its network off.
    fn enforces_sandbox(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone)]
pub struct ProcessSpec {
    /// Absolute path, looked up before and never taken from the working folder.
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env_set: BTreeMap<String, String>,
    pub env_remove: Vec<String>,
    /// Names of the backend's environment that look like secrets and that the user keeps for this
    /// agent, such as cloud keys for an agent that signs in through a cloud. Only the user's own
    /// settings fill it, never a project; the backend's own secrets are never kept.
    pub env_keep: Vec<String>,
}

pub struct ChildIo {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub control: Arc<dyn ChildControl>,
}

#[async_trait]
pub trait ChildControl: Send + Sync {
    fn pid(&self) -> Option<u32>;
    /// The last part of stderr, for error messages.
    fn stderr_tail(&self) -> String;
    async fn wait(&self) -> ExitInfo;
    /// Asks the whole process tree to end, and ends it by force after `grace`.
    async fn stop(&self, grace: Duration) -> ExitInfo;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("no job {0}")]
    NotFound(JobId),
    #[error("damaged record {path}: {reason}")]
    Damaged { path: PathBuf, reason: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Where a job stands in the order of a page.
pub fn page_key(record: &JobRecord) -> (Millis, &str) {
    (record.info.created, record.info.id.as_str())
}

/// The order of a page of jobs: oldest first (the default) or newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageOrder {
    #[default]
    Oldest,
    Newest,
}

impl PageOrder {
    /// How two jobs stand in this order, by their `page_key`.
    pub fn compare(self, a: (Millis, &str), b: (Millis, &str)) -> Ordering {
        match self {
            Self::Oldest => a.cmp(&b),
            Self::Newest => b.cmp(&a),
        }
    }
}

/// One page of job records. The filters apply while the store reads the records.
#[derive(Debug, Clone)]
pub struct PageQuery {
    /// The key of the last job of the page before, in `order`: only jobs after it.
    pub after: Option<(Millis, JobId)>,
    pub order: PageOrder,
    /// Only jobs in one of these states. Empty means any state.
    pub states: Vec<JobState>,
    /// Only jobs whose id starts with this.
    pub prefix: Option<String>,
    /// Jobs to leave out, because the caller holds them in memory and judges them there.
    pub skip: HashSet<JobId>,
    pub limit: usize,
}

impl PageQuery {
    /// Whether a job passes the state and id filters.
    pub fn matches(&self, id: &str, state: JobState) -> bool {
        (self.states.is_empty() || self.states.contains(&state))
            && self.prefix.as_deref().is_none_or(|prefix| id.starts_with(prefix))
    }

    /// Whether a job with this key comes after the page before, in `order`.
    pub fn is_after(&self, key: (Millis, &str)) -> bool {
        self.after.as_ref().is_none_or(|(created, id)| {
            self.order.compare(key, (*created, id.as_str())) == Ordering::Greater
        })
    }
}

/// Keeps jobs and their events on disk. A crash at any moment must leave readable records.
/// Implemented by the crate `store`. Calls may block, so the engine runs them off the async threads.
pub trait Store: Send + Sync {
    /// All jobs, and the highest event number ever used.
    fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError>;
    fn save(&self, record: &JobRecord) -> Result<(), StoreError>;
    fn append(&self, event: &Event) -> Result<(), StoreError>;
    /// The copy of a text that is stored and sent: a store that masks secrets returns the masked
    /// text. Without an override the text is kept as it is.
    fn masked_text(&self, text: &str) -> String {
        text.to_owned()
    }
    /// One job's record, or `None` when there is no such job. Without an override it reads them all.
    fn record(&self, job: &str) -> Result<Option<JobRecord>, StoreError> {
        Ok(self.load()?.0.into_iter().find(|record| record.info.id == job))
    }
    /// One page for `job.list`: at most `limit` records that match the query, in its order. A store
    /// overrides this so that it reads one record at a time.
    fn page(&self, query: &PageQuery) -> Result<Vec<JobRecord>, StoreError> {
        let mut page: Vec<JobRecord> = self
            .load()?
            .0
            .into_iter()
            .filter(|record| {
                !query.skip.contains(&record.info.id)
                    && query.matches(&record.info.id, record.info.state)
                    && query.is_after(page_key(record))
            })
            .collect();
        page.sort_by(|a, b| query.order.compare(page_key(a), page_key(b)));
        page.truncate(query.limit);
        Ok(page)
    }
    /// Events of one job with a number above `after`, oldest first.
    fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError>;
    /// Deletes finished jobs and shortens logs beyond the limits. Returns the deleted jobs.
    fn sweep(&self, keep: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError>;
    /// The agent sessions remembered per folder, as they were last saved.
    fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError>;
    fn save_sessions(&self, sessions: &[SessionMemory]) -> Result<(), StoreError>;
    /// Whether the job queue is paused, as it was last saved. Nothing saved means not paused. An
    /// unreadable state is an error: the engine then stays paused rather than start jobs.
    fn queue_paused(&self) -> Result<bool, StoreError> {
        Ok(false)
    }
    /// Saves the pause state of the job queue, atomically. A store that cannot keep it refuses.
    fn save_queue_paused(&self, _paused: bool) -> Result<(), StoreError> {
        Err(StoreError::Io(std::io::Error::other("this store cannot keep the queue state")))
    }
    /// The usage notices already sent, as keys: one per agent, window, reset period and level. Nothing
    /// saved means none was sent. A store that cannot keep them gives none back.
    fn usage_notices(&self) -> Result<Vec<String>, StoreError> {
        Ok(Vec::new())
    }
    /// Saves the usage notices already sent, atomically. A store that cannot keep them refuses.
    fn save_usage_notices(&self, _keys: &[String]) -> Result<(), StoreError> {
        Err(StoreError::Io(std::io::Error::other("this store cannot keep the usage notices")))
    }
    /// The job costs kept so far. A store that cannot keep them gives none back.
    fn usage_costs(&self) -> Result<Vec<JobCost>, StoreError> {
        Ok(Vec::new())
    }
    /// Saves the job costs, atomically. A store that cannot keep them refuses.
    fn save_usage_costs(&self, _costs: &[JobCost]) -> Result<(), StoreError> {
        Err(StoreError::Io(std::io::Error::other("this store cannot keep the job costs")))
    }
    /// What the last sweep saved, or `None` when nothing was saved yet.
    fn sweep_mark(&self) -> Result<Option<SweepMark>, StoreError> {
        Ok(None)
    }
    /// Saves what a sweep saw, atomically. When this fails, the sweep deletes nothing.
    fn save_sweep_mark(&self, _mark: SweepMark) -> Result<(), StoreError> {
        Ok(())
    }
    /// Writes what the store holds back for a later event, which will not come. Called at shutdown.
    fn release_held(&self) -> Result<(), StoreError> {
        Ok(())
    }
}

/// What a sweep saw, so that old jobs are never deleted on one reading of the wall clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SweepMark {
    /// The wall clock at the sweep.
    pub seen: Millis,
    /// How long the backend still has to run with a steady clock before anything is deleted.
    pub hold: Millis,
}

#[derive(Debug, Clone)]
pub struct Retention {
    pub finished_jobs: usize,
    pub finished_days: u32,
    pub log_bytes_per_job: u64,
}

impl Default for Retention {
    fn default() -> Self {
        Self { finished_jobs: 500, finished_days: 30, log_bytes_per_job: 50 * 1024 * 1024 }
    }
}

/// Chooses agent and model. Pure: no clock, no network, no files. Implemented by the crate `router`.
pub trait Planner: Send + Sync {
    /// `Err` holds a sentence for the user, for example when no agent is installed.
    fn plan(
        &self,
        request: &PlanRequest,
        agents: &[AgentInfo],
        usage: &[UsageReport],
        now: Millis,
    ) -> Result<Plan, String>;
}

/// Who is calling. Checked by the crate `transport` before the first request.
#[derive(Debug, Clone, Default)]
pub struct Peer {
    pub pid: Option<u32>,
    /// The caller was started by an agent of this backend. Such callers may not start jobs.
    pub is_agent_child: bool,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub const INVALID_PARAMS: i64 = -32602;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INTERNAL: i64 = -32603;
    pub const NOT_FOUND: i64 = -32001;
    pub const NOT_ALLOWED: i64 = -32002;
    pub const WRONG_STATE: i64 = -32003;
    /// `settings.apply` was based on an old or missing revision. `data` carries `settings` and `revision` now.
    pub const REVISION_STALE: i64 = -32004;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
}

pub enum Reply {
    Value(Value),
    /// The first value answers the call, the rest are sent as `event` notifications.
    Stream(Value, mpsc::Receiver<Value>),
}

/// Answers calls. Implemented by the crate `engine`, called by `transport`.
///
/// A call is dropped without notice when its client disconnects or the server stops, so `call` may
/// stop at any await point. Work that must finish, such as writing the job table, belongs in a
/// step that cannot be cut in half.
#[async_trait]
pub trait Handler: Send + Sync {
    async fn call(&self, peer: &Peer, method: &str, params: Value) -> Result<Reply, RpcError>;

    /// What a client says in `hello` beyond the protocol version. A refusal refuses the greeting.
    fn greeted(&self, _params: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    /// Facts that the answer to `hello` carries beyond the protocol version. Empty by default.
    fn hello_extras(&self) -> Map<String, Value> {
        Map::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gone_session_says_how_to_start_again() {
        let error = AgentError::SessionGone("abc".into());
        let text = error.to_string();
        assert!(text.contains("abc") && text.contains("fresh"), "{text}");
    }
}

#[cfg(test)]
mod host_notes_tests {
    #[test]
    fn a_warning_is_told_once() {
        let (sender, mut events) = tokio::sync::mpsc::channel(4);
        let notes = super::HostNotes::new(sender);
        notes.warn_once("text");
        notes.clone().warn_once("text");
        assert!(events.try_recv().is_ok());
        assert!(events.try_recv().is_err(), "told twice");
    }

    use super::*;

    /// The notices that arrive within `wait`, read until it is over.
    fn notices_within(events: &mut mpsc::Receiver<AdapterEvent>, wait: Duration) -> Vec<String> {
        let until = std::time::Instant::now() + wait;
        let mut texts = Vec::new();
        loop {
            while let Ok(event) = events.try_recv() {
                if let EventBody::Notice { text, .. } = event.body {
                    texts.push(text);
                }
            }
            if std::time::Instant::now() >= until {
                return texts;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A pause long enough that a loop of refusals in one test stays in one window.
    const WINDOW: Duration = Duration::from_millis(500);

    #[test]
    fn a_burst_is_one_notice_that_lists_five_hosts_and_counts_the_rest() {
        let (sender, mut events) = mpsc::channel(64);
        let notes = HostNotes::with_pause(sender, WINDOW);
        for n in 0..12 {
            notes.refused_host(&format!("host{n}.example"));
            notes.refused_host(&format!("host{n}.example"));
        }
        let told = notices_within(&mut events, Duration::from_secs(2));
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains(
                "host0.example, host1.example, host2.example, host3.example, host4.example and 7 more"
            ),
            "{}",
            told[0]
        );
        assert!(!told[0].contains("host5.example"), "{}", told[0]);
        assert!(told[0].contains("allow_hosts"), "{}", told[0]);
    }

    #[test]
    fn a_host_that_an_earlier_notice_named_is_not_told_again() {
        let (sender, mut events) = mpsc::channel(64);
        let notes = HostNotes::with_pause(sender, WINDOW);
        notes.refused_host("first.example");
        assert_eq!(notices_within(&mut events, Duration::from_secs(2)).len(), 1);
        notes.refused_host("first.example");
        assert!(notices_within(&mut events, Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn a_new_host_refused_later_gets_one_more_notice_with_only_the_new_names() {
        let (sender, mut events) = mpsc::channel(64);
        let notes = HostNotes::with_pause(sender, WINDOW);
        notes.refused_host("first.example");
        assert_eq!(notices_within(&mut events, Duration::from_secs(2)).len(), 1);
        notes.refused_host("first.example");
        notes.refused_host("later.example");
        let told = notices_within(&mut events, Duration::from_secs(2));
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].ends_with(
                ": later.example. To allow a host, add its name to the allow_hosts setting"
            ),
            "{}",
            told[0]
        );
    }

    #[test]
    fn a_session_gets_at_most_three_notices() {
        let (sender, mut events) = mpsc::channel(64);
        let notes = HostNotes::with_pause(sender, WINDOW);
        let mut told = Vec::new();
        for n in 0..5 {
            notes.refused_host(&format!("host{n}.example"));
            told.extend(notices_within(&mut events, Duration::from_secs(1)));
        }
        assert_eq!(told.len(), 3, "{told:?}");
        assert!(
            told[2].contains("host2.example") && !told[2].contains("host3.example"),
            "{}",
            told[2]
        );
    }

    #[test]
    fn control_characters_are_removed_and_the_length_is_limited() {
        let (sender, mut events) = mpsc::channel(8);
        let notes = HostNotes::with_pause(sender, WINDOW);
        notes.refused_host("bad\u{7}\u{1b}[31m.example");
        notes.refused_host(&"a".repeat(1000));
        let told = notices_within(&mut events, Duration::from_secs(2));
        assert_eq!(told.len(), 1);
        assert!(!told[0].chars().any(char::is_control), "{:?}", told[0]);
        assert!(told[0].contains("bad[31m.example"), "{:?}", told[0]);
        assert!(told[0].contains(&"a".repeat(253)), "{:?}", told[0]);
        assert!(!told[0].contains(&"a".repeat(254)), "{:?}", told[0]);
    }

    #[test]
    fn an_empty_host_is_not_told() {
        let (sender, mut events) = mpsc::channel(8);
        HostNotes::with_pause(sender, WINDOW).refused_host("\u{7}");
        assert!(notices_within(&mut events, Duration::from_secs(1)).is_empty());
    }
}
