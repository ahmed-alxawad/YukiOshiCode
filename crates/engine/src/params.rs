//! Parameters of the calls, checked as they come in.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use yukioshi_agent_protocol::{
    AgentChoice, AgentKind, Answer, JobSpec, JobState, RpcError, SendMode,
};

const MAX_TEXT: usize = 1024 * 1024;
const MAX_CLIENT_ID: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub job: String,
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
