//! Interfaces between the crates of the backend.

use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::Value;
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

#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub policy: Policy,
    pub output_schema: Option<Value>,
    /// The agent's own session id to continue.
    pub resume: Option<String>,
    /// Added to the agent's own instructions.
    pub instructions: Option<String>,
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

/// Starts child processes with piped stdin and stdout. Implemented by the crate `supervisor`, and
/// for tests by `testing::PlainSpawner`.
#[async_trait]
pub trait Spawner: Send + Sync {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError>;
}

#[derive(Debug, Clone)]
pub struct ProcessSpec {
    /// Absolute path, looked up before and never taken from the working folder.
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env_set: BTreeMap<String, String>,
    pub env_remove: Vec<String>,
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

/// Keeps jobs and their events on disk. A crash at any moment must leave readable records.
/// Implemented by the crate `store`. Calls may block, so the engine runs them off the async threads.
pub trait Store: Send + Sync {
    /// All jobs, and the highest event number ever used.
    fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError>;
    fn save(&self, record: &JobRecord) -> Result<(), StoreError>;
    fn append(&self, event: &Event) -> Result<(), StoreError>;
    /// Events of one job with a number above `after`, oldest first.
    fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError>;
    /// Deletes finished jobs and shortens logs beyond the limits. Returns the deleted jobs.
    fn sweep(&self, keep: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError>;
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
}
