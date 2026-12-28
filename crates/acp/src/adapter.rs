//! The `Adapter` for an ACP program: Antigravity (`agy acp`) or OpenCode (`opencode acp`).

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde_json::json;
use tokio::{io::AsyncReadExt, sync::mpsc};
use yukioshi_agent_protocol::{
    Abilities, Access, Action, Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, ChildIo,
    Effect, Isolation, Millis, Network, Policy, PolicyRule, ProcessSpec, ResumeAs, SandboxPlan,
    Session, SessionSpec, SessionSummary, Spawner, UsageReport,
};

use crate::host::reading_policy;
use crate::{
    host::{Host, STOP_GRACE},
    launch::{Launch, OPENCODE_TOOLS_NOTICE},
    rpc::to_agent_error,
    session, usage,
    wire::{Caps, sessions_from_acp_list},
};

const VERSION_LIMIT: Duration = Duration::from_secs(15);
/// Time for one `session/list` call.
const LIST_LIMIT: Duration = Duration::from_secs(30);
const USAGE_LIMIT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: u64 = 1024 * 1024;
/// The end of the refusal: "this agent does not support ...". Says why and what the user can do.
const UNASKED: &str = "asking before each command, file change, network access, file read and \
    tool use: Antigravity and OpenCode cannot do that yet, so give the job full access, network and \
    an allow-everything rule for all five, or use Claude Code or Codex";
/// Read-only or project-only access without asking is safe only while the sandbox holds the job.
const SANDBOX_OFF: &str = "running read-only or project-only without asking while the agent sandbox \
    is off: the sandbox is what keeps the job in its folder, so turn it on, or give full access and \
    an allow-everything rule (Antigravity and OpenCode cannot ask yet)";
const RULE_DENY: &str = "running without asking with a deny rule, which the sandbox cannot enforce \
    (Antigravity and OpenCode cannot ask yet): remove the rule, or use Claude Code or Codex";
const RULE_ASK: &str = "running without asking with an ask rule (Antigravity and OpenCode cannot \
    ask yet): remove the rule, or use Claude Code or Codex";
const RULE_ONE_TARGET: &str = "running without asking with a rule for one command, file or address, \
    which the sandbox cannot check (Antigravity and OpenCode cannot ask yet): use a * allow rule, or \
    use Claude Code or Codex";
/// The `service` network is held only by the outer sandbox; without it the job could reach any host.
const SERVICE_NEEDS_SANDBOX: &str = "the service network needs the sandbox around the program, and it is off: \
    turn the sandbox on, or choose the full or no network";

const NETWORK_UNASKED: &str = "network access without asking: the sandbox does not limit where the \
    job connects, so give the job an allow-all network rule, or turn network off";

pub struct AcpAdapter {
    launch: Launch,
    host: Arc<Host>,
    /// Whether the sandbox is on now. When set, it decides `launch.sandboxed` at each open, so that a
    /// change of the user's setting applies to the sessions opened after it.
    live_sandbox: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl AcpAdapter {
    pub fn new(launch: Launch, spawner: Arc<dyn Spawner>) -> Self {
        let host = Arc::new(Host::new(launch.clone(), spawner));
        Self { launch, host, live_sandbox: None }
    }

    /// Reads the sandbox setting at each open, instead of the value the launch was made with.
    pub fn with_live_sandbox(mut self, live: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.live_sandbox = Some(live);
        self
    }

    /// The launch as it is for a session opened now.
    fn launch_now(&self) -> Launch {
        match &self.live_sandbox {
            Some(live) => Launch { sandboxed: live(), ..self.launch.clone() },
            None => self.launch.clone(),
        }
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
        match self.host.reading_process(&temp).await {
            Ok(process) => {
                info.abilities = self.abilities(process.caps);
                info.models = self.host.models().await;
            }
            Err(err) => info.problem = Some(err.to_string()),
        }
        // A version check or a read ends its process at once, unless a session is using it.
        self.host.end_unused().await;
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
        if let Some(why) = refusal(&self.launch_now(), &spec.policy) {
            return Err(AgentError::Unsupported(why));
        }
        // ACP's fork is not verified for these programs. Resuming the original session instead would
        // change it, so a fork is refused.
        if spec.resume_as == ResumeAs::Fork {
            return Err(AgentError::Unsupported("forking a session"));
        }
        if spec.effort.is_some() {
            session::note(&events, "the effort setting is not sent over ACP, so it is ignored")
                .await;
        }
        if spec.instructions.is_some() {
            session::note(&events, "the instructions are not sent over ACP, so they are ignored")
                .await;
        }
        // Said once for each session that opens with the asking setup, which denies these tools.
        let notice = (self.launch.asks_before_actions && self.launch.kind == AgentKind::Opencode)
            .then_some(OPENCODE_TOOLS_NOTICE);
        session::open(self.host.clone(), spec, events, notice).await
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

    /// Asks the agent for its sessions of the folder, when it offers `session/list`. Otherwise the
    /// answer is `Unsupported`, and the backend lists the sessions it ran itself.
    async fn list_sessions(&self, folder: &Path) -> Result<Vec<SessionSummary>, AgentError> {
        let plan =
            SandboxPlan::of_job(self.launch.kind, &reading_policy(), None, Isolation::Sandbox);
        let process = self.host.process(folder, &plan).await?;
        if !process.caps.list {
            return Err(AgentError::Unsupported("listing sessions"));
        }
        let params = json!({ "cwd": folder });
        let result = process
            .call("session/list", params, Some(LIST_LIMIT))
            .await
            .map_err(|error| to_agent_error(error, "listing the sessions"))?;
        Ok(sessions_from_acp_list(&result, folder))
    }
}

/// Why a job may not start, or `None` when it may. A program that asks is left to its requests,
/// which the policy answers (see `permission.rs`). One that does not ask runs what the policy lets
/// it do without a question, so it starts only when the policy allows everything, or when the
/// sandbox holds it to its folder and no rule needs a question the sandbox cannot answer.
pub(crate) fn refusal(launch: &Launch, policy: &Policy) -> Option<&'static str> {
    // This agent cannot limit its own network, so `service` holds only inside the sandbox, whatever
    // the rules say and whether or not the agent asks.
    if policy.network == Network::Service && !launch.sandboxed {
        return Some(SERVICE_NEEDS_SANDBOX);
    }
    if launch.asks_before_actions || allows_everything(policy) {
        return None;
    }
    if !matches!(policy.access, Access::ReadOnly | Access::Project) {
        return Some(UNASKED);
    }
    if !launch.sandboxed {
        return Some(SANDBOX_OFF);
    }
    // Rules are answers to questions. With no question asked, a deny or an ask cannot be kept,
    // and an allow for one command cannot be held to that command. An allow for all of an action
    // is what the sandbox already bounds.
    for rule in &policy.rules {
        if holds_without_asking(rule) {
            continue;
        }
        match (rule.effect, rule.pattern == "*") {
            (Effect::Deny, _) => return Some(RULE_DENY),
            (Effect::Ask, _) => return Some(RULE_ASK),
            (Effect::Allow, false) => return Some(RULE_ONE_TARGET),
            (Effect::Allow, true) => {}
        }
    }
    // The sandbox cuts the network off when the policy has none, and does not limit it otherwise.
    // A job with network needs an explicit allow for it, because nothing would ask for it.
    if policy.network.permitted() && !policy.rules.iter().any(|rule| rule.action == Action::Network)
    {
        return Some(NETWORK_UNASKED);
    }
    None
}

/// Whether the policy already lets every command, file change, network access, file read and tool
/// call through without a question. Needed when the program does not ask, because then no request
/// reaches the backend, and a denied action would run anyway.
fn allows_everything(policy: &Policy) -> bool {
    policy.access == Access::Full
        && policy.network.permitted()
        && [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
            .into_iter()
            .all(|action| allows_all_of(policy, action))
}

/// The clients' standing "no jobs inside jobs" rule. The job tools are never handed to a program over
/// ACP (no MCP server is named to it), so there is nothing to ask about and the rule already holds.
fn holds_without_asking(rule: &PolicyRule) -> bool {
    rule.action == Action::Tool && rule.pattern == "agents" && rule.effect == Effect::Deny
}

/// Every rule for the action is an allow, and one of them allows any text.
fn allows_all_of(policy: &Policy, action: Action) -> bool {
    let rules = || {
        let of_action =
            move |rule: &&PolicyRule| rule.action == action && !holds_without_asking(rule);
        policy.rules.iter().filter(of_action)
    };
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
        env_keep: Vec::new(),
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use yukioshi_agent_protocol::{Policy, PolicyRule};

    use super::*;

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    fn policy(
        access: Access,
        network: yukioshi_agent_protocol::Network,
        rules: Vec<PolicyRule>,
    ) -> Policy {
        Policy { access, network, rules }
    }

    fn sandboxed_launch() -> Launch {
        Launch::opencode(PathBuf::from("/bin/true"), Vec::new()).with_sandbox(true)
    }

    fn unsandboxed_launch() -> Launch {
        Launch::opencode(PathBuf::from("/bin/true"), Vec::new())
    }

    #[test]
    fn the_standing_no_nested_jobs_rule_does_not_refuse_a_job_but_other_denies_do() {
        let nested = rule(Action::Tool, "agents", Effect::Deny);
        let network = rule(Action::Network, "*", Effect::Allow);
        let p = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Service,
            vec![nested.clone(), network],
        );
        assert_eq!(refusal(&sandboxed_launch(), &p), None);
        for other in [
            rule(Action::Tool, "other", Effect::Deny),
            rule(Action::Command, "agents", Effect::Deny),
        ] {
            let p = policy(
                Access::Project,
                yukioshi_agent_protocol::Network::Off,
                vec![nested.clone(), other],
            );
            assert_eq!(refusal(&sandboxed_launch(), &p), Some(RULE_DENY));
        }
    }

    /// The refusal tells the user what to allow. Allowing what it names must be enough, so the
    /// refusal names every action that `allows_everything` checks.
    #[test]
    fn the_refusal_names_every_action_that_allowing_everything_needs() {
        let every = [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool];
        for word in ["command", "file change", "network", "file read", "tool use"] {
            assert!(UNASKED.contains(word), "{word} is not named in {UNASKED}");
        }
        let all = every.into_iter().map(|action| rule(action, "*", Effect::Allow)).collect();
        let full = policy(Access::Full, yukioshi_agent_protocol::Network::Full, all);
        assert_eq!(refusal(&unsandboxed_launch(), &full), None);
        let three = [Action::Command, Action::Edit, Action::Network]
            .into_iter()
            .map(|action| rule(action, "*", Effect::Allow))
            .collect();
        let named = policy(Access::Full, yukioshi_agent_protocol::Network::Full, three);
        assert_eq!(refusal(&unsandboxed_launch(), &named), Some(UNASKED));
    }

    #[test]
    fn the_service_network_needs_the_outer_sandbox_even_with_allow_everything() {
        let rules = [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
            .into_iter()
            .map(|action| rule(action, "*", Effect::Allow))
            .collect();
        let service = policy(Access::Full, yukioshi_agent_protocol::Network::Service, rules);
        assert_eq!(refusal(&unsandboxed_launch(), &service), Some(SERVICE_NEEDS_SANDBOX));
        assert_eq!(refusal(&sandboxed_launch(), &service), None);
        let full = policy(Access::Full, yukioshi_agent_protocol::Network::Full, Vec::new());
        assert_eq!(refusal(&unsandboxed_launch(), &full), Some(UNASKED));
    }

    #[test]
    fn read_only_or_project_access_starts_without_asking_only_with_the_sandbox_on() {
        for access in [Access::ReadOnly, Access::Project] {
            let p = policy(access, yukioshi_agent_protocol::Network::Off, Vec::new());
            assert_eq!(refusal(&sandboxed_launch(), &p), None, "{access:?} with the sandbox on");
            assert_eq!(refusal(&unsandboxed_launch(), &p), Some(SANDBOX_OFF), "{access:?}");
        }
    }

    #[test]
    fn full_access_without_an_allow_everything_rule_is_refused_even_with_the_sandbox() {
        let p = policy(Access::Full, yukioshi_agent_protocol::Network::Off, Vec::new());
        assert_eq!(refusal(&sandboxed_launch(), &p), Some(UNASKED));
    }

    #[test]
    fn allow_everything_starts_as_before_whether_or_not_the_sandbox_is_on() {
        let rules = [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
            .into_iter()
            .map(|action| rule(action, "*", Effect::Allow))
            .collect();
        let p = policy(Access::Full, yukioshi_agent_protocol::Network::Full, rules);
        assert_eq!(refusal(&unsandboxed_launch(), &p), None);
        assert_eq!(refusal(&sandboxed_launch(), &p), None);
    }

    #[test]
    fn a_deny_or_an_ask_rule_is_refused_because_nothing_would_answer_it() {
        let deny = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Command, "*", Effect::Deny)],
        );
        assert_eq!(refusal(&sandboxed_launch(), &deny), Some(RULE_DENY));
        let ask = policy(
            Access::ReadOnly,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Edit, "*", Effect::Ask)],
        );
        assert_eq!(refusal(&sandboxed_launch(), &ask), Some(RULE_ASK));
    }

    #[test]
    fn a_rule_for_one_command_or_file_is_refused_because_the_sandbox_cannot_check_it() {
        let one = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Command, "git *", Effect::Allow)],
        );
        assert_eq!(refusal(&sandboxed_launch(), &one), Some(RULE_ONE_TARGET));
    }

    #[test]
    fn an_allow_for_all_of_an_action_is_kept_inside_the_sandbox() {
        let all = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Command, "*", Effect::Allow)],
        );
        assert_eq!(refusal(&sandboxed_launch(), &all), None);
    }

    #[test]
    fn network_without_a_network_rule_is_refused_and_with_one_it_starts() {
        let without = policy(Access::Project, yukioshi_agent_protocol::Network::Full, Vec::new());
        assert_eq!(refusal(&sandboxed_launch(), &without), Some(NETWORK_UNASKED));
        let with = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Full,
            vec![rule(Action::Network, "*", Effect::Allow)],
        );
        assert_eq!(refusal(&sandboxed_launch(), &with), None);
    }

    #[test]
    fn an_asking_program_is_left_to_its_requests() {
        let asks = Launch { asks_before_actions: true, ..unsandboxed_launch() };
        let deny = policy(
            Access::ReadOnly,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Command, "*", Effect::Deny)],
        );
        assert_eq!(refusal(&asks, &deny), None);
    }
}
