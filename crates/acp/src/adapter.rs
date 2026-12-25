//! The `Adapter` for an ACP program: Antigravity (`agy acp`) or OpenCode (`opencode acp`).

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use tokio::{io::AsyncReadExt, sync::mpsc};
use yukioshi_agent_protocol::{
    Abilities, Access, Action, Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, ChildIo,
    Effect, Millis, Policy, ProcessSpec, Session, SessionSpec, Spawner, UsageReport,
};

use crate::{
    host::{Host, STOP_GRACE},
    launch::Launch,
    session, usage,
    wire::Caps,
};

const VERSION_LIMIT: Duration = Duration::from_secs(15);
const USAGE_LIMIT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: u64 = 1024 * 1024;
/// The end of the refusal: "this agent does not support ...". Says why and what the user can do.
const UNASKED: &str = "asking before each command, file change and network access: Antigravity \
    cannot do that yet, so give the job full access, network and an allow-everything rule for all \
    three, or use Claude Code or Codex";

pub struct AcpAdapter {
    launch: Launch,
    host: Arc<Host>,
}

impl AcpAdapter {
    pub fn new(launch: Launch, spawner: Arc<dyn Spawner>) -> Self {
        let host = Arc::new(Host::new(launch.clone(), spawner));
        Self { launch, host }
    }

    fn abilities(&self, caps: Caps) -> Abilities {
        Abilities {
            steer: false,
            resume: caps.load || caps.resume,
            output_schema: false,
            permission_requests: self.launch.asks_before_actions,
            usage: self.launch.usage_args.is_some(),
        }
    }

    fn usage_source(&self) -> &'static str {
        match self.launch.kind {
            AgentKind::Antigravity => "agy usage",
            _ => "opencode acp",
        }
    }
}

#[async_trait]
impl Adapter for AcpAdapter {
    fn kind(&self) -> AgentKind {
        self.launch.kind
    }

    /// Reads the version, starts the process and asks it what it can do. Spends no quota.
    async fn probe(&self) -> Result<AgentInfo, AgentError> {
        let program = self.launch.program.clone();
        let mut info = AgentInfo {
            kind: self.launch.kind,
            program: None,
            version: None,
            models: Vec::new(),
            abilities: self.abilities(Caps::default()),
            problem: None,
        };
        if !program.is_file() {
            info.problem = Some(format!("{} is not installed", program_name(&self.launch)));
            return Ok(info);
        }
        info.program = Some(program.clone());
        let temp = std::env::temp_dir();
        info.version = run_once(
            self.host.spawner().as_ref(),
            &program,
            &[version_arg()],
            &temp,
            VERSION_LIMIT,
        )
        .await
        .ok()
        .and_then(|text| text.lines().next().map(|line| line.trim().to_string()))
        .filter(|line| !line.is_empty());
        match self.host.process(&temp).await {
            Ok(process) => {
                info.abilities = self.abilities(process.caps);
                info.models = process.models();
            }
            Err(err) => info.problem = Some(err.to_string()),
        }
        Ok(info)
    }

    async fn open(
        &self,
        spec: SessionSpec,
        events: mpsc::Sender<AdapterEvent>,
    ) -> Result<Box<dyn Session>, AgentError> {
        if spec.output_schema.is_some() {
            return Err(AgentError::Unsupported("an output schema"));
        }
        if !self.launch.asks_before_actions && !allows_everything(&spec.policy) {
            return Err(AgentError::Unsupported(UNASKED));
        }
        if spec.effort.is_some() {
            session::note(&events, "the effort setting is not sent over ACP, so it is ignored")
                .await;
        }
        session::open(self.host.clone(), spec, events).await
    }

    /// Reads the quota of `agy usage`. OpenCode does not report its quota, so the answer is unknown.
    async fn usage(&self) -> Result<UsageReport, AgentError> {
        let fetched = now_millis();
        let Some(args) = self.launch.usage_args.as_deref() else {
            return Ok(UsageReport {
                agent: self.launch.kind,
                windows: Vec::new(),
                fetched,
                source: self.usage_source().into(),
                note: Some("unknown: this agent does not report its quota over ACP".into()),
            });
        };
        let text = run_once(
            self.host.spawner().as_ref(),
            &self.launch.program,
            args,
            &std::env::temp_dir(),
            USAGE_LIMIT,
        )
        .await?;
        let models = self.host.models().await;
        Ok(UsageReport {
            agent: self.launch.kind,
            windows: usage::windows_from_agy(&text, &models),
            fetched,
            source: self.usage_source().into(),
            note: None,
        })
    }

    async fn shutdown(&self) {
        self.host.shutdown().await;
    }
}

/// Whether the policy already lets every command, file change, network access, file read and tool
/// call through without a question. Needed when the program does not ask, because then no request
/// reaches the backend, and a denied action would run anyway.
fn allows_everything(policy: &Policy) -> bool {
    policy.access == Access::Full
        && policy.network
        && [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
            .into_iter()
            .all(|action| allows_all_of(policy, action))
}

/// Every rule for the action is an allow, and one of them allows any text.
fn allows_all_of(policy: &Policy, action: Action) -> bool {
    let rules = || policy.rules.iter().filter(move |rule| rule.action == action);
    rules().all(|rule| rule.effect == Effect::Allow) && rules().any(|rule| rule.pattern == "*")
}

fn version_arg() -> std::ffi::OsString {
    "--version".into()
}

fn program_name(launch: &Launch) -> String {
    launch
        .program
        .file_stem()
        .map_or_else(|| "the agent".to_string(), |stem| stem.to_string_lossy().into_owned())
}

fn now_millis() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as Millis)
}

/// Runs a program that answers once and ends, and returns its output. Its input is closed at once.
async fn run_once(
    spawner: &dyn Spawner,
    program: &Path,
    args: &[std::ffi::OsString],
    cwd: &Path,
    limit: Duration,
) -> Result<String, AgentError> {
    let spec = ProcessSpec {
        program: program.to_path_buf(),
        args: args.to_vec(),
        cwd: cwd.to_path_buf(),
        env_set: Default::default(),
        env_remove: Vec::new(),
    };
    let ChildIo { stdin, mut stdout, control } = spawner.spawn(spec).await?;
    drop(stdin);
    let read = async {
        let mut output = Vec::new();
        (&mut stdout).take(OUTPUT_LIMIT).read_to_end(&mut output).await.map(|_| output)
    };
    let output = match tokio::time::timeout(limit, read).await {
        Ok(output) => output?,
        Err(_) => {
            control.stop(Duration::ZERO).await;
            return Err(AgentError::Timeout(limit));
        }
    };
    let info = control.stop(STOP_GRACE).await;
    if info.code != Some(0) {
        return Err(AgentError::Exited(format!(
            "{} ended with code {:?}",
            program.display(),
            info.code
        )));
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}
