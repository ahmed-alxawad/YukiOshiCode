//! Data types of the backend. They are also the wire format: JSON-RPC 2.0, one object per line.

use std::{collections::BTreeMap, ops::Add, path::PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::parts::Isolation;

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

/// How far a job or a terminal may reach out. `off`: no network at all. `service` (the default):
/// only the hosts of its own agent's service, through the backend's relay. `full`: the network as
/// it is, only by the user's choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Network {
    Off,
    #[default]
    Service,
    Full,
}

impl Network {
    /// Whether anything may be reached at all: the permission of a network request, and the agent's
    /// own network setting inside the sandbox.
    pub fn permitted(self) -> bool {
        self != Network::Off
    }

    /// Reads the setting, or the boolean of an older client: `true` was the whole network, `false`
    /// none of it.
    pub fn from_flag_or_level<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Network, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Flag(bool),
            Level(Network),
        }
        Ok(match Either::deserialize(deserializer)? {
            Either::Flag(true) => Network::Full,
            Either::Flag(false) => Network::Off,
            Either::Level(level) => level,
        })
    }
}

/// The same reading for an optional setting: a missing or null value stays `None`.
pub fn optional_network<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Network>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Flag(bool),
        Level(Network),
    }
    Ok(match Option::<Either>::deserialize(deserializer)? {
        None => None,
        Some(Either::Flag(true)) => Some(Network::Full),
        Some(Either::Flag(false)) => Some(Network::Off),
        Some(Either::Level(level)) => Some(level),
    })
}

/// What a job may do. The main program turns its permission rules into this before the start,
/// because those rules live there and not in the backend.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub access: Access,
    #[serde(deserialize_with = "Network::from_flag_or_level")]
    pub network: Network,
    /// Decided by `decide_permission`: a matching deny always wins, and without a match the job
    /// waits for an answer.
    pub rules: Vec<PolicyRule>,
}

impl Policy {
    /// The policy for a session that resumes without a current one from the client. It is never
    /// wider than the stored policy or the default: the narrower access and network setting
    /// win, and only rules that do not allow anything are kept.
    pub fn strictest(stored: &Policy, default: &Policy) -> Policy {
        let rules = stored
            .rules
            .iter()
            .chain(&default.rules)
            .filter(|rule| rule.effect != Effect::Allow)
            .cloned()
            .collect();
        Policy {
            access: stored.access.min(default.access),
            network: stored.network.min(default.network),
            rules,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
    /// Which session of the folder a new job takes. Only `Continue` is the default.
    #[serde(default)]
    pub session: SessionChoice,
    pub title: Option<String>,
    /// Whether the job's agent gets the job tools: it may start and steer child jobs under the
    /// rights of this job. Set by the client from the settings; a child job always has them.
    #[serde(default)]
    pub job_tools: bool,
    /// `docker` asks for the optional agent VM. Absent or `sandbox`: the agent sandbox. A child
    /// is never less isolated than its parent, and a resumed job keeps the stricter isolation.
    #[serde(default)]
    pub isolation: Isolation,
    /// Percent of the agent's quota that this job leaves untouched: the user's setting, sent by
    /// the client. Absent: the router's default. A child job takes its parent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve_percent: Option<f32>,
}

/// How a new job chooses its agent session in a folder.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionChoice {
    /// The session this folder had last, if there is one.
    #[default]
    Continue,
    /// A new session, even when the folder has one.
    Fresh,
    /// A session of this folder, named by its exact id. Refused when the session may be in use
    /// elsewhere: the answer then names the two ways, `Fork` and `Take`.
    Pick(String),
    /// A new session that starts from the named session of this folder; the named one is kept.
    Fork(String),
    /// The named session of this folder, taken over even though it may be in use elsewhere.
    Take(String),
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
    /// How the agent pays for the job, as the program reported it. Absent in older records, which
    /// read as `unknown`.
    #[serde(default)]
    pub billing: Billing,
    pub turns: u32,
    pub restarts: u32,
    /// When a held job goes on.
    pub held_until: Option<Millis>,
    pub error: Option<String>,
    /// The network level of the job's policy at its last start or reopen. Kept over a restart. A
    /// record written before this field shows the default level.
    #[serde(default)]
    pub network: Network,
    /// What the job really runs in: `docker` when the VM runs it, whether the job asked for it or
    /// the user turned the VM on for every job. A record written before this field shows sandbox.
    #[serde(default)]
    pub isolation: Isolation,
    /// Set when the agent's own sandbox is off at the job's last start, so that only YukiOshi's
    /// sandbox protects it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_outer_sandbox: bool,
}

/// An agent session that a folder had, kept apart from the job records so that it outlives the
/// sweep that deletes old jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMemory {
    pub agent: AgentKind,
    /// The folder as the job kept it: its real path.
    pub folder: PathBuf,
    pub session: String,
    /// The job that had the session last.
    pub job: JobId,
    pub created: Millis,
}

/// A session that an agent lists for a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: Option<String>,
    pub updated: Option<Millis>,
    /// The session changed within the last minute, so it may be open in the user's own agent.
    /// Left out when false, and always false where the agent does not show it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub possibly_in_use: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The sessions of a folder for one agent. When the agent has no safe way to list its sessions,
/// `agent_lists` is false and `sessions` are the ones YukiOshi ran in the folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionList {
    pub agent_lists: bool,
    pub sessions: Vec<SessionSummary>,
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
    /// Working time in milliseconds that is not yet a whole minute of the time limit. Kept so that
    /// a restart does not lose it.
    #[serde(default)]
    pub worked: Millis,
    /// The policy the session reopens with once the running turn ends, when a message or a parent
    /// asked for one. Kept so that a restart does not lose a stricter one. Absent in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_policy: Option<Policy>,
    /// The last turn was cut off and no turn has ended since. Kept so that a restart while the job
    /// waits still continues it with the continue note. Absent in older records.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// A text is on its way to the agent and its confirmation is not stored yet. Kept so that a
    /// restart knows the agent may already have taken it. Absent in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivering: Option<Delivering>,
    /// The backend's clock when the hold of a held job was last saved. A restart that finds the
    /// clock set back moves the hold back by the same amount, as a running backend does. Absent in
    /// older records and for jobs that are not held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_clock: Option<Millis>,
}

/// The mark of a text that goes to the agent: stored before the send, cleared when the agent
/// confirms the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivering {
    /// The text's id: the length of the stored task when the text was given.
    pub text: u64,
    /// How many times the text was sent again after a crash that left the mark open.
    #[serde(default)]
    pub repeats: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobResult {
    pub job: JobId,
    pub state: JobState,
    pub text: Option<String>,
    pub structured: Option<Value>,
    /// The files that the agent reported as changed with its own edit and write actions, with the
    /// kind of change, in the order of the first change. A file that a shell command created or
    /// changed is not listed, because no edit action reports it. For those, look at the folder
    /// itself (for example `git status` in the job's folder).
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

/// What the jobs of one agent and model cost, as averages. `percent_avg` and `window` are set only
/// when the job's use of the window was measured with no other job of the agent running; otherwise
/// they are `None`. Kept across restarts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobCost {
    pub agent: AgentKind,
    pub model: Option<String>,
    pub jobs: u32,
    pub tokens_avg: u64,
    pub percent_avg: Option<f64>,
    pub window: Option<String>,
    /// How many measured jobs the average of `percent_avg` holds. Missing in old records: 0.
    #[serde(default)]
    pub percent_jobs: u32,
}

/// How a job is paid for: from the account's API key, from a subscription sign-in, or not known
/// (the program did not say).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Billing {
    Api,
    Subscription,
    #[default]
    Unknown,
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
    /// How the job is paid for, as the program reported it. Never `unknown`: that is not sent.
    Billing {
        billing: Billing,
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
    /// For permissions: every name the request touches, when the adapter could list all of them.
    /// `Some(list)` is complete, and an empty list means it names nothing. `None` means the adapter
    /// does not know every name, so the policy decides only from `target`, and a request that
    /// names nothing still asks unless a deny rule covers it. Additive: older clients omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<String>>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_job_record_without_a_network_level_reads_as_the_default_level() {
        let text = r#"{"id":"j1","agent":"claude","state":"idle","cwd":"/work","created":1,"updated":1,"last_seq":0,"requests":[],"tokens":{"cache_read":0,"cache_write":0,"input":0,"output":0},"turns":0,"restarts":0}"#;
        let info: JobInfo = serde_json::from_str(text).expect("an older record still reads");
        assert_eq!(info.network, Network::default());
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["network"], serde_json::json!("service"));
    }

    #[test]
    fn a_session_summary_marks_a_possibly_open_session_only_when_true() {
        let plain =
            SessionSummary { id: "a".into(), title: None, updated: None, possibly_in_use: false };
        let wire = serde_json::to_value(&plain).unwrap();
        assert!(wire.get("possibly_in_use").is_none(), "{wire}");
        let old: SessionSummary = serde_json::from_value(json!({"id": "a"})).unwrap();
        assert!(!old.possibly_in_use);
        let busy = SessionSummary { possibly_in_use: true, ..plain };
        let wire = serde_json::to_value(&busy).unwrap();
        assert_eq!(wire["possibly_in_use"], json!(true));
    }

    #[test]
    fn fork_and_take_are_session_choices_with_their_own_wire_form() {
        let fork: JobSpec = serde_json::from_value(json!({
            "prompt": "go", "cwd": "/w", "session": {"fork": "abc"}
        }))
        .unwrap();
        assert_eq!(fork.session, SessionChoice::Fork("abc".into()));
        let take: JobSpec = serde_json::from_value(json!({
            "prompt": "go", "cwd": "/w", "session": {"take": "abc"}
        }))
        .unwrap();
        assert_eq!(take.session, SessionChoice::Take("abc".into()));
    }

    #[test]
    fn a_job_spec_without_a_session_choice_continues_and_a_pick_names_its_id() {
        let spec: JobSpec = serde_json::from_value(serde_json::json!({
            "prompt": "go", "cwd": "/w"
        }))
        .unwrap();
        assert_eq!(spec.session, SessionChoice::Continue);
        let pick: JobSpec = serde_json::from_value(serde_json::json!({
            "prompt": "go", "cwd": "/w", "session": {"pick": "abc"}
        }))
        .unwrap();
        assert_eq!(pick.session, SessionChoice::Pick("abc".into()));
        let fresh: JobSpec = serde_json::from_value(serde_json::json!({
            "prompt": "go", "cwd": "/w", "session": "fresh"
        }))
        .unwrap();
        assert_eq!(fresh.session, SessionChoice::Fresh);
    }

    #[test]
    fn a_job_spec_asks_for_docker_by_its_wire_word_and_sandbox_is_the_default() {
        let spec: JobSpec = serde_json::from_value(json!({
            "prompt": "go", "cwd": "/w"
        }))
        .unwrap();
        assert_eq!(spec.isolation, Isolation::Sandbox);
        let docker: JobSpec = serde_json::from_value(json!({
            "prompt": "go", "cwd": "/w", "isolation": "docker"
        }))
        .unwrap();
        assert_eq!(docker.isolation, Isolation::Docker);
        assert!(Isolation::Docker > Isolation::Sandbox, "the stricter one is the larger");
    }

    fn rule(effect: Effect) -> PolicyRule {
        PolicyRule { action: Action::Command, pattern: "make*".into(), effect }
    }

    #[test]
    fn a_resumed_policy_is_never_wider_than_the_stored_one_or_the_default() {
        let stored = Policy {
            access: Access::Full,
            network: Network::Full,
            rules: vec![rule(Effect::Allow), rule(Effect::Deny), rule(Effect::Ask)],
        };
        let strict = Policy::strictest(&stored, &Policy::default());
        assert_eq!(strict.access, Access::Project);
        assert_eq!(strict.network, Network::Service);
        assert_eq!(strict.rules, vec![rule(Effect::Deny), rule(Effect::Ask)]);
    }

    #[test]
    fn a_stored_read_only_policy_stays_read_only() {
        let stored = Policy { access: Access::ReadOnly, ..Policy::default() };
        assert_eq!(Policy::strictest(&stored, &Policy::default()).access, Access::ReadOnly);
    }

    /// The new field is additive: a request without it is the same as before on the wire, and an
    /// older client's request parses with it unset.
    #[test]
    fn a_request_without_targets_keeps_its_wire_form() {
        let request = Request {
            id: "r".into(),
            kind: RequestKind::Permission,
            title: "run".into(),
            detail: None,
            action: Some(Action::Command),
            target: Some("ls".into()),
            targets: None,
            options: Vec::new(),
        };
        let wire = serde_json::to_value(&request).expect("json");
        assert!(wire.get("targets").is_none(), "{wire}");
        let old: Request = serde_json::from_value(json!({
            "id": "r", "kind": "permission", "title": "run", "detail": null,
            "action": "command", "target": "ls"
        }))
        .expect("an old request parses");
        assert_eq!(old.targets, None);
        let listed: Request = serde_json::from_value(json!({
            "id": "c", "kind": "permission", "title": "change", "detail": null,
            "action": "edit", "target": null, "targets": ["/w/a", "/w/b"]
        }))
        .expect("a listed request parses");
        assert_eq!(listed.targets, Some(vec!["/w/a".to_string(), "/w/b".to_string()]));
    }
}
