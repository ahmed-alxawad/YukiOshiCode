//! The Claude Code adapter. Starts the installed `claude` program, one process per session.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::{OnceCell, mpsc};
use yukioshi_agent_jobtools::handover;
use yukioshi_agent_protocol::{
    Abilities, Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, AgentSandbox, ChildIo,
    EventBody, HostNotes, Level, Millis, ModelInfo, ModelSize, Network, ONLY_OUTER_NOTE, Policy,
    ProcessSpec, ProjectRoot, ResumeAs, SandboxPlan, Session, SessionSpec, SessionSummary, Spawner,
    UsageReport, project_root,
};

use crate::args::{
    INSTRUCTIONS_FILE, help_has_instruction_file, instruction_arg, session_args, session_variables,
};
use crate::job_tools;
use crate::session::{CLOSE_GRACE, ClaudeSession, start};
use crate::sessions;
use crate::settings::{read_user_allow_rules, settings_for};
use crate::usage::usage_report;

/// Events waiting for the caller. When they are full, the reader waits instead of collecting them.
const EVENT_BUFFER: usize = 256;
/// Longest output of `claude --help` that is read, and how long its process may take.
const HELP_LIMIT: u64 = 1 << 20;
const HELP_WAIT: Duration = Duration::from_secs(30);
/// Refusal of the `service` network without the outer sandbox, which is the only limit there is.
pub(crate) const SERVICE_NEEDS_SANDBOX: &str = "the service network needs the sandbox around the program, and it is off: turn the sandbox on, or choose the full or no network";

pub struct ClaudeAdapter {
    spawner: Arc<dyn Spawner>,
    /// Absolute path of the installed program. The caller looks it up, never the working folder.
    program: PathBuf,
    /// The working folder of the processes that answer probe and usage requests. The caller
    /// gives a folder of its own.
    scratch: PathBuf,
    /// Claude Code's configuration folder. `None` means the default one, read when needed.
    config: Option<PathBuf>,
    /// Whether this program reads the instructions from a file. Asked once, when it is needed.
    reads_instruction_file: OnceCell<bool>,
}

impl ClaudeAdapter {
    pub fn new(spawner: Arc<dyn Spawner>, program: PathBuf, scratch: PathBuf) -> Self {
        Self { spawner, program, scratch, config: None, reads_instruction_file: OnceCell::new() }
    }

    /// Uses another configuration folder than `CLAUDE_CONFIG_DIR` or `~/.claude`. For tests.
    pub fn with_config_dir(mut self, dir: PathBuf) -> Self {
        self.config = Some(dir);
        self
    }

    fn config(&self) -> Option<PathBuf> {
        self.config.clone().or_else(sessions::config_dir)
    }

    fn process(&self, cwd: PathBuf, args: Vec<OsString>) -> ProcessSpec {
        ProcessSpec {
            program: self.program.clone(),
            args,
            cwd,
            env_set: BTreeMap::new(),
            env_remove: session_variables(),
            env_keep: Vec::new(),
        }
    }

    /// A process for the questions that need no session: the version, the models, the usage.
    async fn start_quiet(&self) -> Result<(ClaudeSession, Value), AgentError> {
        std::fs::create_dir_all(&self.scratch)?;
        let spec = SessionSpec {
            isolation: Default::default(),
            resume_as: Default::default(),
            cwd: self.scratch.clone(),
            model: None,
            effort: None,
            policy: Policy { network: Network::Off, ..Policy::default() },
            output_schema: None,
            resume: None,
            instructions: None,
            job_tools: None,
        };
        let project = project_root(&spec.cwd);
        let settings = job_settings(&spec.policy, &project)?;
        let mut args = session_args(&spec, &settings)?;
        args.extend(job_tools::args(&spec)?);
        let process = self.process(spec.cwd.clone(), args);
        let (events, mut received) = mpsc::channel::<AdapterEvent>(EVENT_BUFFER);
        // Nothing reads these events, so they are read here and dropped.
        tokio::spawn(async move { while received.recv().await.is_some() {} });
        let plan = SandboxPlan::of_job(
            AgentKind::Claude,
            &spec.policy,
            spec.job_tools.as_ref(),
            spec.isolation,
        );
        start(self.spawner.as_ref(), process, &plan, events).await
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
        // Claude Code has no network limit of its own: `service` is only held by the outer sandbox.
        if spec.policy.network == Network::Service && !self.spawner.enforces_sandbox() {
            return Err(AgentError::Unsupported(SERVICE_NEEDS_SANDBOX));
        }
        let mut plan = SandboxPlan::of_job(
            AgentKind::Claude,
            &spec.policy,
            spec.job_tools.as_ref(),
            spec.isolation,
        );
        // A host that the relay refuses is told to this job, through its own events.
        plan.notes = Some(HostNotes::new(events.clone()));
        let project = project_root(&spec.cwd);
        let mut settings = job_settings(&spec.policy, &project)?;
        // Asked at every start: a system where Claude's sandbox cannot start inside ours.
        let own_sandbox = self.spawner.agent_sandbox(&spec.cwd, &plan).await?;
        if own_sandbox == AgentSandbox::OnlyOuter {
            // The start refuses unless it really puts this process in the jail.
            plan.outer_required = true;
            only_outer_sandbox(&mut settings);
            let text = ONLY_OUTER_NOTE.to_string();
            let note = EventBody::Notice { level: Level::Warning, text };
            // A closed channel means the job is gone, and then the start is of no use either.
            let _ = events.send(note.into()).await;
        }
        let mut args = session_args(&spec, &settings)?;
        if self.resume_forks(&spec) {
            args.push(OsString::from("--fork-session"));
        }
        args.extend(job_tools::args(&spec)?);
        args.extend(self.instruction_args(&spec).await?);
        let process = self.process(spec.cwd.clone(), args);
        let (session, _) =
            start(self.spawner.as_ref(), process, &plan, events).await.map_err(not_installed)?;
        Ok(Box::new(session))
    }

    async fn list_sessions(&self, folder: &Path) -> Result<Vec<SessionSummary>, AgentError> {
        let Some(config) = self.config() else { return Ok(Vec::new()) };
        let folder = folder.to_path_buf();
        tokio::task::spawn_blocking(move || sessions::list(&config, &folder, SystemTime::now()))
            .await
            .map_err(io::Error::other)?
            .map_err(AgentError::from)
    }

    async fn usage(&self) -> Result<UsageReport, AgentError> {
        let (session, _) = self.start_quiet().await.map_err(not_installed)?;
        let answer = session.usage().await;
        session.stop(CLOSE_GRACE).await;
        Ok(usage_report(&answer?, now_millis()))
    }

    /// Every process belongs to one session, and each session ends with its own.
    async fn shutdown(&self) {}
}

impl ClaudeAdapter {
    /// The arguments that give the job's instructions. In a file in the job's own folder when the
    /// job has one and this Claude Code reads it, else on the command line, short texts only.
    async fn instruction_args(&self, spec: &SessionSpec) -> Result<Vec<OsString>, AgentError> {
        let Some(text) = &spec.instructions else { return Ok(Vec::new()) };
        if let Some(tools) = &spec.job_tools
            && self.reads_instruction_file().await
        {
            let path = tools.folder.join(INSTRUCTIONS_FILE);
            handover::write_private(&path, text)?;
            let arg = format!("--append-system-prompt-file={}", path.display());
            return Ok(vec![OsString::from(arg)]);
        }
        Ok(vec![instruction_arg(text)?])
    }

    /// Whether the program reads instructions from a file. The answer is kept once it is known;
    /// a probe that fails counts as no, and is asked again next time.
    async fn reads_instruction_file(&self) -> bool {
        let answer = self
            .reads_instruction_file
            .get_or_try_init(|| async {
                let help = self.help_text().await?;
                Ok::<bool, AgentError>(help_has_instruction_file(&help))
            })
            .await;
        answer.copied().unwrap_or(false)
    }

    /// The text of `claude --help`. It starts through the sandbox like the other quiet processes.
    async fn help_text(&self) -> Result<String, AgentError> {
        std::fs::create_dir_all(&self.scratch)?;
        let policy = Policy { network: Network::Off, ..Policy::default() };
        let process = self.process(self.scratch.clone(), vec![OsString::from("--help")]);
        let plan = SandboxPlan::of_job(AgentKind::Claude, &policy, None, Default::default());
        let ChildIo { stdin, mut stdout, control } = self.spawner.spawn_for(process, &plan).await?;
        drop(stdin);
        let mut output = Vec::new();
        let mut limited = (&mut stdout).take(HELP_LIMIT);
        let outcome = tokio::time::timeout(HELP_WAIT, limited.read_to_end(&mut output)).await;
        control.stop(CLOSE_GRACE).await;
        match outcome {
            Ok(read) => {
                read?;
                Ok(String::from_utf8_lossy(&output).into_owned())
            }
            Err(_) => Err(AgentError::Timeout(HELP_WAIT)),
        }
    }

    /// Whether the resume forks the session. A plain resume forks when the session may be in use
    /// or when the configuration folder is not known, so that a running session is never written.
    /// The user's own choice is followed as it was made.
    fn resume_forks(&self, spec: &SessionSpec) -> bool {
        let Some(id) = &spec.resume else { return false };
        match spec.resume_as {
            ResumeAs::Fork => true,
            ResumeAs::TakeOver => false,
            ResumeAs::Plain => match self.config() {
                Some(config) => sessions::fork_needed(&config, &spec.cwd, id, SystemTime::now()),
                None => true,
            },
        }
    }
}

/// Turns Claude Code's own sandbox off in a job's settings. Its permission rules stay as they are.
fn only_outer_sandbox(settings: &mut Value) {
    settings["sandbox"] = json!({ "enabled": false });
}

/// The job's settings with the user's allow rules turned into asks. Refused when the user's file
/// cannot be read, since its allow rules would then be unknown.
fn job_settings(policy: &Policy, project: &ProjectRoot) -> Result<Value, AgentError> {
    let user_allow = read_user_allow_rules().map_err(invalid_input)?;
    settings_for(policy, project, &user_allow).map_err(invalid_input)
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

#[cfg(test)]
mod only_outer_tests {
    use super::*;

    #[test]
    fn without_its_own_sandbox_claude_keeps_every_permission_rule() {
        let project = project_root(&std::env::temp_dir());
        let mut settings = settings_for(&Policy::default(), &project, &[]).expect("valid");
        let before = settings.clone();
        only_outer_sandbox(&mut settings);
        assert_eq!(settings["sandbox"], json!({ "enabled": false }));
        assert_eq!(settings["permissions"], before["permissions"]);
        assert_eq!(settings["permissions"]["defaultMode"], before["permissions"]["defaultMode"]);
    }
}
