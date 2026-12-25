//! Data types of the backend. They are also the wire format: JSON-RPC 2.0, one object per line.

use std::{collections::BTreeMap, ops::Add, path::PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Milliseconds since 1970.
pub type Millis = u64;
pub type JobId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Claude,
    Codex,
    Antigravity,
    Opencode,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentChoice {
    #[default]
    Auto,
    Claude,
    Codex,
    Antigravity,
    Opencode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInfo {
    pub kind: AgentKind,
    /// The program the user installed. Missing when there is none.
    pub program: Option<PathBuf>,
    pub version: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    #[serde(default)]
    pub abilities: Abilities,
    /// Why the agent cannot be used right now, in words for the user.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: Option<String>,
    #[serde(default)]
    pub size: ModelSize,
    #[serde(default)]
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Abilities {
    /// Takes a message while a turn is running.
    pub steer: bool,
    pub resume: bool,
    pub output_schema: bool,
    pub permission_requests: bool,
    pub usage: bool,
}

/// What a job may do. The main program turns its permission rules into this before the start,
/// because those rules live there and not in the backend.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub access: Access,
    pub network: bool,
    /// Decided by `decide_permission`: a matching deny always wins, and without a match the job
    /// waits for an answer.
    pub rules: Vec<PolicyRule>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    ReadOnly,
    /// Writes only inside the working folder.
    #[default]
    Project,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyRule {
    pub action: Action,
    /// `*` stands for any text, everything else is literal.
    pub pattern: String,
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Command,
    Edit,
    Read,
    Network,
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    Deny,
    Ask,
}

/// Parameters of `job.start`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    /// Chosen by the client. A second start with the same id returns the first job.
    pub client_id: Option<String>,
    #[serde(default)]
    pub agent: AgentChoice,
    pub prompt: String,
    pub cwd: PathBuf,
    /// Give the job a git worktree of its own.
    #[serde(default)]
    pub worktree: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default)]
    pub policy: Policy,
    /// JSON schema for the final answer.
    pub output_schema: Option<Value>,
    #[serde(default)]
    pub limits: Limits,
    pub parent: Option<JobId>,
    /// The agent's own session id, to continue a session that exists already.
    pub resume: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub minutes: Option<u32>,
    pub turns: Option<u32>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Starting,
    Working,
    /// Needs an answer to a request. Never answered by the backend itself without a rule.
    Waiting,
    /// The turn is over, the session can take the next message.
    Idle,
    /// The quota is used up. Continues after the reset.
    Held,
    Done,
    Failed,
    Stopped,
}

impl JobState {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Stopped)
    }

    /// The backend must not end while a job is in such a state.
    pub fn keeps_backend_alive(self) -> bool {
        !self.is_final() && self != Self::Idle
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: JobId,
    pub client_id: Option<String>,
    pub title: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub state: JobState,
    pub cwd: PathBuf,
    pub worktree: Option<PathBuf>,
    pub parent: Option<JobId>,
    pub native_session_id: Option<String>,
    pub created: Millis,
    pub updated: Millis,
    pub last_seq: u64,
    #[serde(default)]
    pub requests: Vec<Request>,
    #[serde(default)]
    pub tokens: Tokens,
    pub turns: u32,
    pub restarts: u32,
    /// When a held job goes on.
    pub held_until: Option<Millis>,
    pub error: Option<String>,
}

/// What the store keeps for a job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub info: JobInfo,
    pub spec: JobSpec,
    /// Whether the store replaced a secret in the task (`spec.prompt`) when it wrote this record.
    /// Records written before this field existed have none; the engine then looks for the
    /// replacement marker, as it always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_masked: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobResult {
    pub job: JobId,
    pub state: JobState,
    pub text: Option<String>,
    pub structured: Option<Value>,
    #[serde(default)]
    pub files: Vec<FileChange>,
    #[serde(default)]
    pub tokens: Tokens,
    pub error: Option<String>,
}

/// What a session used, as the sum of its turns, each turn counted once. An event that carries
/// it gives the running total since the session opened, so the latest one replaces the earlier.
/// A resumed job starts again at zero: what it used before the resume is the engine's to add.
///
/// `input` is input that did not come from the cache. The whole prompt is `input + cache_read +
/// cache_write`. `output` includes reasoning. `cost_usd` is the cost the agent reports, in US
/// dollars, or `None` when it reports none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost_usd: Option<f64>,
}

impl Add for Tokens {
    type Output = Tokens;

    fn add(self, other: Tokens) -> Tokens {
        Tokens {
            input: self.input + other.input,
            output: self.output + other.output,
            cache_read: self.cache_read + other.cache_read,
            cache_write: self.cache_write + other.cache_write,
            cost_usd: match (self.cost_usd, other.cost_usd) {
                (None, None) => None,
                (before, now) => Some(before.unwrap_or(0.0) + now.unwrap_or(0.0)),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    /// Counts up over all jobs, so that a client can go on where it stopped.
    pub seq: u64,
    pub job: JobId,
    pub time: Millis,
    /// Set when the event comes from a subagent of the agent: the id of the tool call behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_tool: Option<String>,
    #[serde(flatten)]
    pub body: EventBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventBody {
    State {
        state: JobState,
    },
    Started {
        native_session_id: Option<String>,
        model: Option<String>,
    },
    /// A piece of a message that is still being written.
    Text {
        delta: String,
    },
    /// A complete message.
    Message {
        text: String,
    },
    Thinking {
        delta: String,
    },
    Tool(ToolCall),
    FileChange(FileChange),
    Request(Request),
    RequestClosed {
        id: String,
        answer: Option<Answer>,
    },
    Tokens(Tokens),
    TurnEnd(TurnEnd),
    Usage(UsageReport),
    Notice {
        level: Level,
        text: String,
    },
    Exit {
        code: Option<i32>,
        reason: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub title: Option<String>,
    pub status: ToolStatus,
    pub input: Option<Value>,
    pub output: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: PathBuf,
    pub kind: ChangeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Changed,
    Deleted,
}

/// Something the agent wants to know before it goes on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub kind: RequestKind,
    pub title: String,
    pub detail: Option<String>,
    /// For permissions: what the policy rules are matched against.
    pub action: Option<Action>,
    /// For permissions: what the policy rules are matched against. It is `Some` only when it names
    /// everything the request touches, in full. A request that touches several things, or that
    /// names nothing, has `None`, and a blank value counts as `None`. The engine never remembers a
    /// blank target as an approval.
    pub target: Option<String>,
    #[serde(default)]
    pub options: Vec<RequestOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Permission,
    Question,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub decision: Decision,
    #[serde(default)]
    pub scope: Scope,
    /// The id of the chosen option, for questions.
    pub option: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Deny,
    Reply,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Once,
    Session,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnEnd {
    pub outcome: Outcome,
    pub structured: Option<Value>,
    pub error: Option<String>,
    /// For `Outcome::Limit`: when the quota is back.
    pub resets_at: Option<Millis>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
    Interrupted,
    Limit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendMode {
    /// Into the turn that is running. Falls back to `Queue` when the agent cannot do that.
    #[default]
    Steer,
    /// As the next turn.
    Queue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageReport {
    pub agent: AgentKind,
    pub windows: Vec<UsageWindow>,
    pub fetched: Millis,
    /// Where the numbers come from, for the user.
    pub source: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageWindow {
    /// For example "5 hours" or "week".
    pub name: String,
    pub percent_left: f32,
    pub resets_at: Option<Millis>,
    pub minutes: Option<u32>,
    /// Set when the window counts for one model only.
    pub model: Option<String>,
}

/// Question to the planner, also the parameters of `plan.preview`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanRequest {
    pub agent: AgentChoice,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub output_schema: bool,
    /// The job's policy allows every action, so an agent that cannot ask for permission may run it.
    pub allow_all: bool,
    /// Percent of each quota that automatic choices leave untouched, by agent.
    pub reserve: BTreeMap<AgentKind, f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub agent: AgentKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// One sentence for the user.
    pub reason: String,
    pub others: Vec<PlanAlternative>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanAlternative {
    pub agent: AgentKind,
    pub percent_left: Option<f32>,
    pub why_not: String,
}
