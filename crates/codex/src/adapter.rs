//! The `Adapter` for Codex: one `codex app-server` for all sessions, driven over stdin and stdout.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, sync::mpsc};
use yukioshi_agent_jobtools::{handover, secret::Secret};
use yukioshi_agent_protocol::{
    Abilities, Access, Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, AgentSandbox,
    EventBody, Isolation, Level, ModelInfo, ModelSize, ONLY_OUTER_NOTE, Policy, ProcessSpec,
    ResumeAs, SandboxPlan, Session, SessionSpec, SessionSummary, Spawner, UsageReport,
};

use crate::{
    hub::Hub,
    params,
    policy::{self, check_reported},
    route::{self, Route, SessionConfig},
    session::CodexSession,
    usage,
    wire::{now_millis, sessions_from_list},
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

/// The app-servers of this backend. Each one serves one project and one sandbox plan (access,
/// network and the job's own endpoint), so no job shares a process with a job that has another
/// project or other rights.
pub struct CodexAdapter {
    spawner: Arc<dyn Spawner>,
    program: PathBuf,
    rpc_timeout: Duration,
    hubs: std::sync::Mutex<Vec<HubEntry>>,
}

/// One app-server, with the project and the sandbox plan it serves.
type HubEntry = ((PathBuf, SandboxPlan), Arc<Hub>);

/// The folder where the backend's own reads (models, usage) run. The sandbox refuses a project
/// that is the home folder or a parent of it, so the temporary folder is used only when it does
/// not hold the home folder. Otherwise the probe runs in a folder that is not above home.
fn probe_folder(temp: &Path, home: Option<&Path>) -> PathBuf {
    match home {
        Some(home) if home.starts_with(temp) => {
            let shared = PathBuf::from("/var/tmp");
            if home.starts_with(&shared) { PathBuf::from("/tmp") } else { shared }
        }
        _ => temp.to_path_buf(),
    }
}

fn probe_folder_here() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    probe_folder(&std::env::temp_dir(), home.as_deref())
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
        Self { spawner, program, rpc_timeout, hubs: std::sync::Mutex::new(Vec::new()) }
    }

    /// The app-server for a project and plan. Ended ones are dropped; a new one is made when none
    /// fits.
    fn hub_for(&self, cwd: &Path, plan: SandboxPlan) -> Arc<Hub> {
        let mut hubs = self.hubs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        hubs.retain(|(_, hub)| !hub.ended());
        if let Some((_, hub)) = hubs
            .iter()
            .find(|((known, known_plan), _)| known.as_path() == cwd && *known_plan == plan)
        {
            return hub.clone();
        }
        let hub =
            Hub::new(self.spawner.clone(), self.program.clone(), self.rpc_timeout, plan.clone());
        hubs.push(((cwd.to_path_buf(), plan), hub.clone()));
        hub
    }

    /// The plan of the backend's own reads (version, models, usage, listing): no job, and only
    /// reading, so the folder it starts in gets no write access.
    fn reading_plan() -> SandboxPlan {
        SandboxPlan::of_job(
            AgentKind::Codex,
            &Policy { access: Access::ReadOnly, ..Policy::default() },
            None,
            Isolation::Sandbox,
        )
    }

    async fn version(&self) -> Result<Option<String>, AgentError> {
        let spec = ProcessSpec {
            program: self.program.clone(),
            args: vec!["--version".into()],
            cwd: std::env::temp_dir(),
            env_set: Default::default(),
            env_remove: vec!["OPENAI_API_KEY".into(), "CODEX_API_KEY".into()],
            env_keep: Vec::new(),
        };
        let mut io = self.spawner.spawn(spec).await.map_err(not_installed)?;
        let mut text = String::new();
        tokio::time::timeout(VERSION_TIMEOUT, io.stdout.read_to_string(&mut text))
            .await
            .map_err(|_| AgentError::Timeout(VERSION_TIMEOUT))??;
        Ok(text.trim().strip_prefix("codex-cli ").map(str::to_string))
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, AgentError> {
        let folder = probe_folder_here();
        let hub = self.hub_for(&folder, Self::reading_plan());
        let conn = hub.connection(&folder).await?;
        let result =
            conn.call("model/list", json!({"includeHidden": false}), hub.rpc_timeout()).await?;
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
        // `thread/fork` is not used yet, so a fork is refused: resuming the thread instead would
        // change the original session.
        if spec.resume_as == ResumeAs::Fork {
            return Err(AgentError::Unsupported("forking a session"));
        }
        let mut plan = SandboxPlan::of_job(
            AgentKind::Codex,
            &spec.policy,
            spec.job_tools.as_ref(),
            spec.isolation,
        );
        // Asked at every start, before anything of the thread exists.
        let own_sandbox = self.spawner.agent_sandbox(&spec.cwd, &plan).await?;
        // A process whose own sandbox is off is started, and shared, only as one that the jail must hold.
        plan.outer_required = own_sandbox == AgentSandbox::OnlyOuter;
        let hub = self.hub_for(&spec.cwd, plan);
        let conn = hub.connection(&spec.cwd).await?;
        let sandboxed = self.spawner.enforces_sandbox();
        let mut settings = policy::settings_for(&spec.policy, &spec.cwd, sandboxed);
        if own_sandbox == AgentSandbox::OnlyOuter {
            settings.only_outer_sandbox();
        }
        let job_config = spec.job_tools.as_ref().map(|plan| {
            handover::codex_thread_config(
                &plan.program.to_string_lossy(),
                &plan.endpoint.to_string_lossy(),
                &Secret::new(plan.secret.clone()),
            )
        });
        let config = SessionConfig {
            job_config,
            cwd: spec.cwd.clone(),
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            output_schema: spec.output_schema.clone(),
            settings: settings.clone(),
        };
        let (thread, reported) = match spec.resume.clone() {
            Some(thread) => {
                let reported = conn
                    .call(
                        "thread/resume",
                        params::resume_params(&thread, &config),
                        hub.rpc_timeout(),
                    )
                    .await?;
                (thread, reported)
            }
            None => {
                let reported = conn
                    .call(
                        "thread/start",
                        params::thread_params(&config, spec.instructions.as_deref()),
                        hub.rpc_timeout(),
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
        if let Err(reason) =
            check_reported(&settings, reported.get("approvalPolicy"), reported.get("sandbox"))
        {
            // The thread exists on the server already: let go of it, or its events are never read.
            let released = conn
                .call("thread/unsubscribe", json!({"threadId": thread}), hub.rpc_timeout())
                .await;
            let message = match released {
                Ok(_) => reason,
                Err(error) => format!("{reason}, and the thread could not be let go of: {error}"),
            };
            return Err(AgentError::Protocol(message));
        }
        let route = Arc::new(Route::new(thread.clone(), config, events));
        hub.insert_route(route.clone());
        let mut opened = Vec::new();
        if own_sandbox == AgentSandbox::OnlyOuter {
            let text = ONLY_OUTER_NOTE.to_string();
            opened.push(route::event(EventBody::Notice { level: Level::Warning, text }, None));
        }
        if let Some(text) = settings.notice {
            opened.push(route::event(EventBody::Notice { level: Level::Info, text }, None));
        }
        opened.push(route::event(
            EventBody::Started { native_session_id: Some(thread), model: spec.model },
            None,
        ));
        route.emit(opened).await;
        Ok(Box::new(CodexSession::new(hub.clone(), route)))
    }

    async fn usage(&self) -> Result<UsageReport, AgentError> {
        let folder = probe_folder_here();
        let hub = self.hub_for(&folder, Self::reading_plan());
        let conn = hub.connection(&folder).await?;
        let result = conn.call("account/rateLimits/read", json!({}), hub.rpc_timeout()).await?;
        usage::report_from_rate_limits(result.get("rateLimits"), now_millis())
            .ok_or_else(|| AgentError::Protocol("codex reported no rate limit".into()))
    }

    async fn shutdown(&self) {
        let hubs = std::mem::take(
            &mut *self.hubs.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for (_, hub) in hubs {
            hub.shutdown().await;
        }
    }

    /// Codex lists the threads of a folder itself, so the list is the agent's own.
    async fn list_sessions(&self, folder: &Path) -> Result<Vec<SessionSummary>, AgentError> {
        let hub = self.hub_for(folder, Self::reading_plan());
        let conn = hub.connection(folder).await?;
        let result =
            conn.call("thread/list", params::list_params(folder), hub.rpc_timeout()).await?;
        Ok(sessions_from_list(&result, folder))
    }
}

/// A program that is not on this machine: the job says so instead of trying again.
pub(crate) fn not_installed(error: AgentError) -> AgentError {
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use async_trait::async_trait;
    use yukioshi_agent_protocol::{
        Access, AgentError, ChildIo, JobToolsPlan, ProcessSpec, Spawner,
    };

    use super::*;

    struct Unused;

    #[async_trait]
    impl Spawner for Unused {
        async fn spawn(&self, _spec: ProcessSpec) -> Result<ChildIo, AgentError> {
            Err(AgentError::Exited("no process is started in this test".into()))
        }
    }

    #[test]
    fn a_probe_never_runs_in_a_folder_that_holds_the_home_folder() {
        let home = Path::new("/home/u");
        assert_eq!(probe_folder(Path::new("/home"), Some(home)), PathBuf::from("/var/tmp"));
        assert_eq!(probe_folder(Path::new("/home/u"), Some(home)), PathBuf::from("/var/tmp"));
        assert_eq!(
            probe_folder(Path::new("/var/tmp/yukioshi"), Some(home)),
            PathBuf::from("/var/tmp/yukioshi")
        );
        assert_eq!(probe_folder(Path::new("/home"), None), PathBuf::from("/home"));
    }

    fn plan(access: Access, endpoint: Option<&str>) -> SandboxPlan {
        let tools = endpoint.map(|socket| JobToolsPlan {
            program: PathBuf::from("/opt/yukioshi-agentd"),
            endpoint: PathBuf::from(socket),
            folder: PathBuf::from(socket).parent().unwrap().to_path_buf(),
            secret: "not-used".into(),
            child: false,
        });
        let policy = Policy { access, ..Policy::default() };
        SandboxPlan::of_job(AgentKind::Codex, &policy, tools.as_ref(), Isolation::Sandbox)
    }

    #[test]
    fn one_app_server_serves_one_project_and_one_plan_and_no_job_shares_an_endpoint() {
        let adapter = CodexAdapter::new(Arc::new(Unused), PathBuf::from("/fake/codex"));
        let project = Path::new("/work/a");
        let project_rw = plan(Access::Project, None);
        let first = adapter.hub_for(project, project_rw.clone());
        assert!(Arc::ptr_eq(&first, &adapter.hub_for(project, project_rw.clone())));
        assert!(!Arc::ptr_eq(&first, &adapter.hub_for(Path::new("/work/b"), project_rw.clone())));
        assert!(!Arc::ptr_eq(&first, &adapter.hub_for(project, plan(Access::ReadOnly, None))));
        let job_one = adapter.hub_for(project, plan(Access::Project, Some("/jobs/j1/j1.sock")));
        let job_two = adapter.hub_for(project, plan(Access::Project, Some("/jobs/j2/j2.sock")));
        assert!(!Arc::ptr_eq(&first, &job_one) && !Arc::ptr_eq(&job_one, &job_two));
        assert!(Arc::ptr_eq(
            &job_one,
            &adapter.hub_for(project, plan(Access::Project, Some("/jobs/j1/j1.sock")))
        ));
    }
}
