//! Parameters of the calls, checked as they come in.

use std::path::PathBuf;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use yukioshi_agent_protocol::{
    AgentChoice, AgentKind, Answer, JobSpec, JobState, PageOrder, Policy, RpcError, SendMode,
    SessionChoice, valid_session_id,
};

const MAX_TEXT: usize = 1024 * 1024;
const MAX_CLIENT_ID: usize = 200;
/// The longest title of a job, in characters.
const MAX_TITLE: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub job: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    pub job: String,
    pub title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    pub job: String,
    pub text: String,
    #[serde(default)]
    pub mode: SendMode,
    /// Waits up to this many seconds for the job to answer, then returns its state.
    #[serde(default)]
    pub wait: Option<u64>,
    /// The permission policy of now. Without it the stored one is narrowed, never widened.
    #[serde(default)]
    pub policy: Option<Policy>,
    /// The user's own yes to more access or network than the job has. Without it they are kept.
    #[serde(default)]
    pub widen: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    pub job: String,
    /// The permission policy of now. Without it the stored one is narrowed, never widened.
    #[serde(default)]
    pub policy: Option<Policy>,
    /// The user's own yes to more access or network than the job has. Without it they are kept.
    #[serde(default)]
    pub widen: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub job: String,
    pub request: String,
    pub answer: Answer,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct List {
    pub all: bool,
    /// At most this many jobs. Without it, all of them.
    pub limit: Option<usize>,
    /// The id of the last job of the page before. Only jobs after it are listed, in `order`.
    pub after: Option<String>,
    /// The `created` time of the job named by `after`. With it the page is keyed by that time and
    /// the id, so the job need not be on record any more. Needs `after`.
    pub after_created: Option<u64>,
    /// "oldest" (the default) or "newest". `after` then means the next page in this order.
    #[serde(default)]
    pub order: PageOrder,
    /// Only jobs in one of these states (a state or a list of them). The live state of a job in
    /// memory counts, not the stored one.
    #[serde(default, deserialize_with = "one_or_many")]
    pub state: Option<Vec<JobState>>,
    /// Only jobs whose id starts with this.
    pub prefix: Option<String>,
}

impl List {
    /// The filters and order of this call, checked. A call without filters lists everything.
    pub fn check(&self) -> Result<(), RpcError> {
        if self.state.as_ref().is_some_and(Vec::is_empty) {
            return Err(invalid("state must name at least one job state"));
        }
        if self
            .prefix
            .as_ref()
            .is_some_and(|prefix| prefix.is_empty() || prefix.len() > MAX_CLIENT_ID)
        {
            return Err(invalid("prefix must have 1 to 200 bytes"));
        }
        if self.after_created.is_some() && self.after.is_none() {
            return Err(invalid("after_created needs after"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

fn one_or_many<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(match OneOrMany::<T>::deserialize(deserializer)? {
        OneOrMany::One(one) => vec![one],
        OneOrMany::Many(many) => many,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wait {
    pub jobs: Vec<String>,
    pub seconds: Option<u64>,
    /// Returns as soon as a job is in one of these states. Without them, when it needs an answer,
    /// is idle or has ended.
    #[serde(default)]
    pub states: Vec<JobState>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sessions {
    pub agent: AgentKind,
    pub folder: PathBuf,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Usage {
    pub agent: AgentChoice,
    pub fresh: bool,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Subscribe {
    pub after: u64,
    pub jobs: Option<Vec<String>>,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, message)
}

pub fn unknown(method: &str) -> RpcError {
    RpcError::new(RpcError::METHOD_NOT_FOUND, format!("there is no method {method}"))
}

pub fn read<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    // A call without parameters means an empty object.
    let params = if params.is_null() { serde_json::json!({}) } else { params };
    serde_json::from_value(params).map_err(|error| invalid(error.to_string()))
}

pub fn value(result: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(result)
        .map_err(|error| RpcError::new(RpcError::INTERNAL, error.to_string()))
}

pub fn named(agent: AgentChoice) -> Option<AgentKind> {
    match agent {
        AgentChoice::Auto => None,
        AgentChoice::Claude => Some(AgentKind::Claude),
        AgentChoice::Codex => Some(AgentKind::Codex),
        AgentChoice::Antigravity => Some(AgentKind::Antigravity),
        AgentChoice::Opencode => Some(AgentKind::Opencode),
    }
}

/// The title a job gets, trimmed. An empty or over-long title is refused.
pub fn check_title(title: &str) -> Result<String, RpcError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(invalid("the title is empty"));
    }
    if title.chars().count() > MAX_TITLE {
        return Err(invalid(format!("the title is longer than {MAX_TITLE} characters")));
    }
    Ok(title.to_owned())
}

pub fn check_text(text: &str) -> Result<(), RpcError> {
    if text.trim().is_empty() {
        return Err(invalid("the text is empty"));
    }
    if text.len() > MAX_TEXT {
        return Err(invalid("the text is longer than 1 MiB; put it in a file instead"));
    }
    Ok(())
}

pub fn check_spec(spec: &JobSpec) -> Result<(), RpcError> {
    check_text(&spec.prompt)?;
    if !spec.cwd.is_absolute() || !spec.cwd.is_dir() {
        return Err(invalid(format!("cwd must be a folder, as a full path: {:?}", spec.cwd)));
    }
    let picked = match &spec.session {
        SessionChoice::Pick(id) | SessionChoice::Fork(id) | SessionChoice::Take(id) => {
            Some(id.as_str())
        }
        SessionChoice::Continue | SessionChoice::Fresh => None,
    };
    let mut named = spec.resume.as_deref().into_iter().chain(picked);
    if named.any(|id| !valid_session_id(id)) {
        return Err(invalid("a session id has 1 to 512 bytes and no control characters"));
    }
    if spec.client_id.as_ref().is_some_and(|id| id.is_empty() || id.len() > MAX_CLIENT_ID) {
        return Err(invalid("client_id must have 1 to 200 characters"));
    }
    let cost = spec.limits.cost_usd;
    if spec.limits.turns == Some(0)
        || spec.limits.minutes == Some(0)
        || cost.is_some_and(|cost| cost.is_nan() || cost <= 0.0)
    {
        return Err(invalid("limits must be above zero"));
    }
    Ok(())
}
