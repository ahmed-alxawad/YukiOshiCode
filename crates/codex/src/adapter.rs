//! The `Adapter` for Codex: one `codex app-server` for all sessions, driven over stdin and stdout.

use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, sync::mpsc};
use yukioshi_agent_protocol::{
    Abilities, Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, EventBody, Level,
    ModelInfo, ModelSize, ProcessSpec, Session, SessionSpec, Spawner, UsageReport, project_root,
};

use crate::{
    hub::Hub,
    params,
    policy::{self, check_reported},
    route::{self, Route, SessionConfig},
    session::CodexSession,
    usage,
    wire::now_millis,
};

/// Long enough for a slow start of the app-server, short enough that a stuck call is seen.
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const ABILITIES: Abilities = Abilities {
    steer: true,
    resume: true,
    output_schema: true,
    permission_requests: true,
    usage: true,
};

pub struct CodexAdapter {
    spawner: Arc<dyn Spawner>,
    program: PathBuf,
    hub: Arc<Hub>,
}

impl CodexAdapter {
    /// `program` is the absolute path of the `codex` the user installed.
    pub fn new(spawner: Arc<dyn Spawner>, program: PathBuf) -> Self {
        Self::with_rpc_timeout(spawner, program, DEFAULT_RPC_TIMEOUT)
    }

    pub fn with_rpc_timeout(
        spawner: Arc<dyn Spawner>,
        program: PathBuf,
        rpc_timeout: Duration,
    ) -> Self {
        let hub = Hub::new(spawner.clone(), program.clone(), rpc_timeout);
        Self { spawner, program, hub }
    }

    async fn version(&self) -> Result<Option<String>, AgentError> {
        let spec = ProcessSpec {
            program: self.program.clone(),
            args: vec!["--version".into()],
            cwd: std::env::temp_dir(),
            env_set: Default::default(),
            env_remove: vec!["OPENAI_API_KEY".into(), "CODEX_API_KEY".into()],
        };
        let mut io = self.spawner.spawn(spec).await.map_err(not_installed)?;
        let mut text = String::new();
        tokio::time::timeout(VERSION_TIMEOUT, io.stdout.read_to_string(&mut text))
            .await
            .map_err(|_| AgentError::Timeout(VERSION_TIMEOUT))??;
        Ok(text.trim().strip_prefix("codex-cli ").map(str::to_string))
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, AgentError> {
        let conn = self.hub.connection(&std::env::temp_dir()).await?;
        let result = conn
            .call("model/list", json!({"includeHidden": false}), self.hub.rpc_timeout())
            .await?;
        let models =
            result.get("data").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        Ok(models.iter().filter_map(model_info).collect())
    }
}

#[async_trait]
impl Adapter for CodexAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    async fn probe(&self) -> Result<AgentInfo, AgentError> {
        let version = self.version().await?;
        let models = self.models().await?;
        Ok(AgentInfo {
            kind: AgentKind::Codex,
            program: Some(self.program.clone()),
            version,
            models,
            abilities: ABILITIES,
            problem: None,
        })
    }

    async fn open(
        &self,
        spec: SessionSpec,
        events: mpsc::Sender<AdapterEvent>,
    ) -> Result<Box<dyn Session>, AgentError> {
        let conn = self.hub.connection(&spec.cwd).await?;
        let settings = policy::settings_for(&spec.policy, &spec.cwd);
        let project = project_root(&spec.cwd);
        let config = SessionConfig {
            cwd: spec.cwd.clone(),
            project,
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            output_schema: spec.output_schema.clone(),
            policy: spec.policy.clone(),
            settings: settings.clone(),
        };
        let (thread, reported) = match spec.resume.clone() {
            Some(thread) => {
                let reported = conn
                    .call(
                        "thread/resume",
                        params::resume_params(&thread, &config),
                        self.hub.rpc_timeout(),
                    )
                    .await?;
                (thread, reported)
            }
            None => {
                let reported = conn
                    .call(
                        "thread/start",
                        params::thread_params(&config, spec.instructions.as_deref()),
                        self.hub.rpc_timeout(),
                    )
                    .await?;
                let thread = reported
                    .pointer("/thread/id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AgentError::Protocol("thread/start returned no thread id".into())
                    })?
                    .to_string();
                (thread, reported)
            }
        };
        check_reported(&settings, reported.get("approvalPolicy"), reported.get("sandbox"))
            .map_err(AgentError::Protocol)?;
        let route = Arc::new(Route::new(thread.clone(), config, events));
        self.hub.insert_route(route.clone());
        let mut opened = Vec::new();
        if let Some(text) = settings.notice {
            opened.push(route::event(EventBody::Notice { level: Level::Info, text }, None));
        }
        opened.push(route::event(
            EventBody::Started { native_session_id: Some(thread), model: spec.model },
            None,
        ));
        route.emit(opened).await;
        Ok(Box::new(CodexSession::new(self.hub.clone(), route)))
    }

    async fn usage(&self) -> Result<UsageReport, AgentError> {
        let conn = self.hub.connection(&std::env::temp_dir()).await?;
        let result =
            conn.call("account/rateLimits/read", json!({}), self.hub.rpc_timeout()).await?;
        usage::report_from_rate_limits(result.get("rateLimits"), now_millis())
            .ok_or_else(|| AgentError::Protocol("codex reported no rate limit".into()))
    }

    async fn shutdown(&self) {
        self.hub.shutdown().await;
    }
}

fn not_installed(error: AgentError) -> AgentError {
    match error {
        AgentError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
            AgentError::NotInstalled("codex".into())
        }
        other => other,
    }
}

fn model_info(model: &Value) -> Option<ModelInfo> {
    let id = model.get("model").and_then(Value::as_str)?;
    let efforts = model
        .get("supportedReasoningEfforts")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|effort| {
                    effort.get("reasoningEffort").and_then(Value::as_str).map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ModelInfo {
        id: id.to_string(),
        name: model.get("displayName").and_then(Value::as_str).map(str::to_string),
        // Codex does not say how large a model is, so every model is medium. Not verified otherwise.
        size: ModelSize::Medium,
        efforts,
    })
}
