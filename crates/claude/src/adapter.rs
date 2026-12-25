//! The Claude Code adapter. Starts the installed `claude` program, one process per session.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::mpsc;
use yukioshi_agent_protocol::{
    Abilities, Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, Millis, ModelInfo,
    ModelSize, Policy, ProcessSpec, Session, SessionSpec, Spawner, UsageReport, project_root,
};

use crate::args::{session_args, session_variables};
use crate::session::{CLOSE_GRACE, ClaudeSession, start};
use crate::settings::settings_for;
use crate::usage::usage_report;

/// Events waiting for the caller. When they are full, the reader waits instead of collecting them.
const EVENT_BUFFER: usize = 256;

pub struct ClaudeAdapter {
    spawner: Arc<dyn Spawner>,
    /// Absolute path of the installed program. The caller looks it up, never the working folder.
    program: PathBuf,
    /// The working folder of the processes that answer probe and usage requests. The caller
    /// gives a folder of its own.
    scratch: PathBuf,
}

impl ClaudeAdapter {
    pub fn new(spawner: Arc<dyn Spawner>, program: PathBuf, scratch: PathBuf) -> Self {
        Self { spawner, program, scratch }
    }

    fn process(&self, cwd: PathBuf, args: Vec<OsString>) -> ProcessSpec {
        ProcessSpec {
            program: self.program.clone(),
            args,
            cwd,
            env_set: BTreeMap::new(),
            env_remove: session_variables(),
        }
    }

    /// A process for the questions that need no session: the version, the models, the usage.
    async fn start_quiet(&self) -> Result<(ClaudeSession, Value), AgentError> {
        std::fs::create_dir_all(&self.scratch)?;
        let spec = SessionSpec {
            cwd: self.scratch.clone(),
            model: None,
            effort: None,
            policy: Policy::default(),
            output_schema: None,
            resume: None,
            instructions: None,
        };
        let project = project_root(&spec.cwd);
        let settings = settings_for(&spec.policy, &project).map_err(invalid_input)?;
        let process = self.process(spec.cwd.clone(), session_args(&spec, &settings));
        let (events, mut received) = mpsc::channel::<AdapterEvent>(EVENT_BUFFER);
        // Nothing reads these events, so they are read here and dropped.
        tokio::spawn(async move { while received.recv().await.is_some() {} });
        start(self.spawner.as_ref(), process, spec.policy, project, events).await
    }
}

#[async_trait]
impl Adapter for ClaudeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    async fn probe(&self) -> Result<AgentInfo, AgentError> {
        let (session, answer) = self.start_quiet().await.map_err(not_installed)?;
        session.stop(CLOSE_GRACE).await;
        Ok(AgentInfo {
            kind: AgentKind::Claude,
            program: Some(self.program.clone()),
            version: answer.get("claude_code_version").and_then(Value::as_str).map(str::to_string),
            models: models(&answer),
            abilities: abilities(),
            problem: None,
        })
    }

    async fn open(
        &self,
        spec: SessionSpec,
        events: mpsc::Sender<AdapterEvent>,
    ) -> Result<Box<dyn Session>, AgentError> {
        let project = project_root(&spec.cwd);
        let settings = settings_for(&spec.policy, &project).map_err(invalid_input)?;
        let process = self.process(spec.cwd.clone(), session_args(&spec, &settings));
        let (session, _) =
            start(self.spawner.as_ref(), process, spec.policy, project, events).await?;
        Ok(Box::new(session))
    }

    async fn usage(&self) -> Result<UsageReport, AgentError> {
        let (session, _) = self.start_quiet().await?;
        let answer = session.usage().await;
        session.stop(CLOSE_GRACE).await;
        Ok(usage_report(&answer?, now_millis()))
    }

    /// Every process belongs to one session, and each session ends with its own.
    async fn shutdown(&self) {}
}

fn invalid_input(text: String) -> AgentError {
    AgentError::Io(io::Error::new(io::ErrorKind::InvalidInput, text))
}

fn not_installed(error: AgentError) -> AgentError {
    match error {
        AgentError::Io(ref io_error) if io_error.kind() == io::ErrorKind::NotFound => {
            AgentError::NotInstalled("claude".to_string())
        }
        other => other,
    }
}

fn abilities() -> Abilities {
    Abilities {
        steer: true,
        resume: true,
        output_schema: true,
        permission_requests: true,
        usage: true,
    }
}

fn models(answer: &Value) -> Vec<ModelInfo> {
    let Some(items) = answer.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = item.get("value")?.as_str()?.to_string();
            Some(ModelInfo {
                id,
                name: item.get("displayName").and_then(Value::as_str).map(str::to_string),
                size: ModelSize::default(),
                efforts: item
                    .get("supportedEffortLevels")
                    .and_then(Value::as_array)
                    .map(|levels| {
                        levels.iter().filter_map(Value::as_str).map(str::to_string).collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect()
}

fn now_millis() -> Millis {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
