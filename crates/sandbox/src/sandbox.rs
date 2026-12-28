//! The entry point the supervisor uses. It decides whether a program runs sandboxed and hands the
//! work to the platform module.

use std::collections::HashMap;
#[cfg(unix)]
use std::ffi::OsString;
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use yukioshi_agent_protocol::{
    AgentSandbox, HostNotes, NOT_WRAPPED, Network, ProcessSpec, SandboxPlan,
};

use crate::agent::{Agent, Homes};
use crate::error::SandboxError;
use crate::hidden::HiddenFolders;
#[cfg(target_os = "linux")]
use crate::job_helper::JOB_HELPER_ARG;
#[cfg(target_os = "linux")]
use crate::linux;
use crate::placeholder::{Lease, Ledger, Placed, remove_placeholder};
#[cfg(windows)]
use crate::profile::Profile;
use crate::profile::{Jail, Layout, Root, TargetKind, resolve};
#[cfg(unix)]
use crate::profile::{RelayEnd, create_private};
#[cfg(unix)]
use crate::relay::{Relay, RelayConfig, UserHosts};

/// Whether a start whose agent's own sandbox is already off may go on: the decision taken at the
/// start is still that only YukiOshi's sandbox is used, and the user does not demand both.
fn still_only_outer(decided: AgentSandbox, require_both: bool) -> Result<(), SandboxError> {
    if decided == AgentSandbox::OnlyOuter && !require_both {
        return Ok(());
    }
    Err(SandboxError::Refused(
        "the job is not started: the agent's own sandbox was turned off for it, and the sandbox settings or checks no longer allow that; start the job again".into(),
    ))
}

/// The jail of a job of `plan` in the project `cwd`.
fn jail_of(cwd: &Path, plan: &SandboxPlan) -> Jail {
    Jail {
        agent: Agent::from_kind(plan.agent),
        project: cwd.to_path_buf(),
        access: plan.access,
        network: plan.network,
        endpoint: plan.endpoint.clone(),
        relay: None,
    }
}

/// A program wrapped for one job. It derefs to the wrapped spec. The lease holds the placeholders
/// the job needs, and must live as long as the program does.
#[derive(Debug)]
pub struct Wrapped {
    pub spec: ProcessSpec,
    pub lease: Lease,
}

impl Deref for Wrapped {
    type Target = ProcessSpec;

    fn deref(&self) -> &ProcessSpec {
        &self.spec
    }
}

/// Whether background agents run in the sandbox. The value comes only from the user's own
/// settings; a project, a model or an agent cannot change it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Setting {
    #[default]
    On,
    Off,
}

/// How the relay of the `service` level is set up: the forwarder that runs inside the sandbox, the
/// user's own extra hosts, and where the request lines go.
#[derive(Clone, Default)]
pub struct RelayOptions {
    /// The backend's own binary. It runs the forwarder inside the sandbox (answering `--relay-forward`),
    /// and it is the job helper of a job with its own terminal (answering `--job-helper`).
    pub forwarder: Option<PathBuf>,
    /// The extra hosts that the user allowed (`allow_hosts`), added to every agent's service list.
    pub hosts: Vec<String>,
    /// Receives one line per request, with host names only.
    pub log: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// Tests only: names connected straight to a given address, without DNS and without the address
    /// check. The backend never fills it.
    pub names: HashMap<String, SocketAddr>,
}

impl std::fmt::Debug for RelayOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RelayOptions")
            .field("forwarder", &self.forwarder)
            .field("hosts", &self.hosts)
            .finish_non_exhaustive()
    }
}

/// The Windows launcher that runs a job's program in an AppContainer. Windows has no sandbox
/// unless this is set: without it every job is refused, as before. It is an opt-in because the
/// AppContainer launch has not yet run on a real Windows computer (see tasks/windows-sandbox-design.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsOptions {
    /// The launcher program, `yukioshi-sandbox-windows`, which must be an absolute path to a file.
    pub launcher: PathBuf,
}

/// Why a Windows job is refused when the Windows sandbox was not turned on (the default). The fix
/// names the start option, so the user knows what to change.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_not_turned_on() -> SandboxError {
    SandboxError::Unavailable {
        why: "the Windows sandbox is not turned on".to_owned(),
        fix: "Start yukioshi-agentd with --windows-sandbox on (the launcher yukioshi-sandbox-windows.exe must be in the same folder as yukioshi-agentd), or set the agent sandbox off by your own setting; the job is not started without a sandbox".to_owned(),
    }
}

/// Why a Windows job is refused when the Windows sandbox is on but its launcher file is missing or
/// is not a file.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_launcher_missing(launcher: &std::path::Path) -> SandboxError {
    SandboxError::Unavailable {
        why: format!("the Windows launcher {} is missing or is not a file", launcher.display()),
        fix: "reinstall YukiOshi so that yukioshi-sandbox-windows.exe is next to the backend, or set the agent sandbox off by your own setting; the job is not started without a sandbox".to_owned(),
    }
}

#[derive(Debug, Clone)]
pub struct Sandbox {
    /// Whether the sandbox is on. Shared by every clone, so the user's setting changes them all at once.
    on: Arc<AtomicBool>,
    /// The user demands the agent's own sandbox too. Shared by every clone.
    require_both: Arc<AtomicBool>,
    /// The extra hosts the user allows now. A relay started later takes them; a running relay only narrows.
    user_hosts: Arc<RwLock<Vec<String>>>,
    layout: Layout,
    homes: Homes,
    hidden_also: HiddenFolders,
    tool_dirs: Vec<PathBuf>,
    ledger: Arc<Ledger>,
    relay: Arc<RelayOptions>,
    windows: Option<Arc<WindowsOptions>>,
}

impl Sandbox {
    pub fn new(setting: Setting, layout: Layout) -> Sandbox {
        Sandbox {
            on: Arc::new(AtomicBool::new(setting == Setting::On)),
            require_both: Arc::default(),
            user_hosts: Arc::default(),
            layout,
            homes: Homes::from_env(),
            hidden_also: HiddenFolders::default(),
            tool_dirs: system_dirs(),
            ledger: Arc::default(),
            relay: Arc::default(),
            windows: None,
        }
    }

    /// Refuses a job whose agent's own sandbox cannot start inside ours, instead of turning it off.
    pub fn set_require_agent_sandbox(&self, require: bool) {
        self.require_both.store(require, Ordering::SeqCst);
    }

    pub fn requires_agent_sandbox(&self) -> bool {
        self.require_both.load(Ordering::SeqCst)
    }

    /// Turns on the Windows sandbox with its launcher. Without this call, Windows refuses every job.
    pub fn with_windows(mut self, options: WindowsOptions) -> Sandbox {
        self.windows = Some(Arc::new(options));
        self
    }

    /// Sets how the `service` relay is started. Without a forwarder, a program that asks for that level
    /// is refused rather than started with a wider network.
    pub fn with_relay_options(mut self, options: RelayOptions) -> Sandbox {
        self.user_hosts = Arc::new(RwLock::new(options.hosts.clone()));
        self.relay = Arc::new(options);
        self
    }

    /// The setting now in force. Changed with `set_setting`.
    /// Keeps the folders that clients name in `file`, which no job can read, so that they stay hidden
    /// for jobs that go on after a restart.
    pub fn with_hidden_file(mut self, file: PathBuf) -> Self {
        self.hidden_also = HiddenFolders::kept_in(file);
        self
    }

    /// Replaces what the environment said about moved folders. For tests.
    pub fn with_homes(mut self, homes: Homes) -> Self {
        self.homes = homes;
        self
    }

    /// The folders hidden beyond the fixed ones. Shared with every clone of this sandbox.
    pub fn hidden_folders(&self) -> HiddenFolders {
        self.hidden_also.clone()
    }

    /// Whether the home folder is known. With the sandbox on, the secrets there are hidden, so it
    /// must be known; a backend started with the sandbox off and no HOME has none.
    pub fn has_home(&self) -> bool {
        !self.layout.home.as_os_str().is_empty()
    }

    pub fn setting(&self) -> Setting {
        if self.on.load(Ordering::SeqCst) { Setting::On } else { Setting::Off }
    }

    /// Puts a new setting in force for the programs started from now on, in every clone of this
    /// sandbox. A program that already runs keeps the sandbox it was started with.
    pub fn set_setting(&self, setting: Setting) {
        self.on.store(setting == Setting::On, Ordering::SeqCst);
    }

    /// The extra hosts the user allows now.
    pub fn allowed_hosts(&self) -> Vec<String> {
        self.user_hosts.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Replaces the extra hosts. A running relay stops admitting a host that is dropped here at once;
    /// a host that is added reaches only the relays started after this call.
    pub fn set_allowed_hosts(&self, hosts: Vec<String>) {
        *self.user_hosts.write().unwrap_or_else(PoisonError::into_inner) = hosts;
    }

    /// Looks for the sandbox tools in these folders only. A test uses it to hide the real tools.
    pub fn with_tool_dirs(mut self, dirs: Vec<PathBuf>) -> Sandbox {
        self.tool_dirs = dirs;
        self
    }

    /// Whether a wrapped program runs under a monitor process of the sandbox (bubblewrap's pid
    /// namespace). The monitor does not pass signals on, so the supervisor must signal the agent's
    /// tree itself. Seatbelt replaces the process it starts, so it has no monitor.
    pub fn keeps_monitor(&self) -> bool {
        self.setting() == Setting::On && cfg!(target_os = "linux")
    }

    /// Wraps a program that starts without a job's policy: its project is its working folder.
    pub async fn wrap(&self, spec: ProcessSpec) -> Result<Wrapped, SandboxError> {
        let jail = Jail::for_program(&spec.program, &spec.cwd);
        self.wrap_for(spec, &jail).await
    }

    /// Wraps a program for one job, in the sandbox of the job's plan.
    pub async fn wrap_plan(
        &self,
        spec: ProcessSpec,
        plan: &SandboxPlan,
    ) -> Result<Wrapped, SandboxError> {
        let jail = jail_of(&spec.cwd, plan);
        // Checked again at the start itself, whatever the caller was told before.
        #[cfg(target_os = "linux")]
        let decided = self.own_sandbox_of(&jail).await?;
        // Only Linux ever turns an agent's sandbox off.
        #[cfg(not(target_os = "linux"))]
        let decided = AgentSandbox::Keep;
        if plan.outer_required {
            still_only_outer(decided, self.requires_agent_sandbox())?;
        }
        let wrapped =
            self.wrap_checked(spec, &jail, false, plan.notes.clone(), plan.outer_required).await?;
        // The setting may have changed while the jail was made.
        if plan.outer_required {
            still_only_outer(decided, self.requires_agent_sandbox())?;
        }
        Ok(wrapped)
    }

    /// Wraps a program for one job's jail.
    /// Whether programs started on this system really run inside the operating system's sandbox:
    /// the setting is on and the sandbox tool is usable. Never true where no sandbox exists yet
    /// (Windows today), so a caller must not rely on a limited job there.
    pub fn enforces(&self) -> bool {
        if self.setting() == Setting::Off {
            return false;
        }
        #[cfg(windows)]
        {
            self.windows
                .as_ref()
                .is_some_and(|options| crate::windows::launcher_ready(&options.launcher))
        }
        #[cfg(not(windows))]
        {
            platform::usable(&self.tool_dirs)
        }
    }

    pub async fn wrap_for(&self, spec: ProcessSpec, jail: &Jail) -> Result<Wrapped, SandboxError> {
        self.wrap_with(spec, jail, false, None).await
    }

    /// Wraps a job that has a pseudo-terminal of its own. The starter must make that terminal the job's
    /// controlling terminal (in its own session, set before the program starts). The job then gets no
    /// new session, so Ctrl-C from its terminal reaches it, and its terminal is only the one it was given.
    pub async fn wrap_for_own_terminal(
        &self,
        spec: ProcessSpec,
        jail: &Jail,
    ) -> Result<Wrapped, SandboxError> {
        self.wrap_with(spec, jail, true, None).await
    }

    /// Starts the relay of the `service` level for one program, in its own folder in the job tools.
    #[cfg(unix)]
    fn start_relay(&self, agent: Agent, notes: Option<HostNotes>) -> Result<Relay, SandboxError> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let parent = self.layout.job_tools.join("relays");
        // The job tools hold every job's socket, so the folders made here are private to the user, as
        // `resolve` makes them when they already exist. A folder made with the default mode would be listed.
        create_private(&parent)?;
        let folder = parent.join(format!(
            "{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let service: Vec<String> =
            agent.service_hosts().iter().map(|host| (*host).to_owned()).collect();
        let mut hosts = service.clone();
        hosts.extend(self.allowed_hosts());
        let config = RelayConfig {
            hosts,
            user_hosts: Some(UserHosts { service, now: self.user_hosts.clone() }),
            names: self.relay.names.clone(),
            log: self.relay.log.clone(),
            notes,
        };
        Ok(Relay::start(&folder, config)?)
    }

    /// Whether the agent's own sandbox stays on for a job of this plan, or why the job is refused.
    /// On Linux it is off only where a probe inside our sandbox shows that AppArmor forbids it, the
    /// user does not demand both, and a proof inside exactly the job's jail holds.
    pub async fn agent_sandbox(
        &self,
        cwd: &Path,
        plan: &SandboxPlan,
    ) -> Result<AgentSandbox, SandboxError> {
        #[cfg(target_os = "linux")]
        {
            self.own_sandbox_of(&jail_of(cwd, plan)).await
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cwd, plan);
            Ok(AgentSandbox::Keep)
        }
    }

    #[cfg(target_os = "linux")]
    async fn own_sandbox_of(&self, jail: &Jail) -> Result<AgentSandbox, SandboxError> {
        if self.setting() == Setting::Off
            || !jail.agent.brings_own_sandbox(jail.access, jail.network)
        {
            return Ok(AgentSandbox::Keep);
        }
        let nested = self.nested_bubblewrap(jail).await?;
        let proof = match &nested {
            linux::NestedSandbox::Blocked { label }
                if linux::label_forbids_nesting(label) && !self.requires_agent_sandbox() =>
            {
                self.prove(jail).await?
            }
            linux::NestedSandbox::Blocked { .. } => {
                return linux::own_sandbox_refusal(&nested).map_or(Ok(AgentSandbox::Keep), Err);
            }
            linux::NestedSandbox::Works => String::new(),
        };
        linux::outer_only_decision(&nested, &proof, jail.network)
    }

    /// Runs the sandbox probe inside this sandbox, for a jail of the given agent's project. The probe
    /// is a plain (non-agent) jail.
    #[cfg(target_os = "linux")]
    async fn nested_bubblewrap(&self, jail: &Jail) -> Result<linux::NestedSandbox, SandboxError> {
        let bwrap = linux::find_tool("bwrap", &self.tool_dirs).ok_or_else(linux::missing_tool)?;
        let jail = Jail { agent: Agent::Other, ..jail.clone() };
        let args = vec!["sh".into(), bwrap.into_os_string()];
        let stdout = self.run_inside(&jail, linux::NESTED_PROBE, args).await?;
        match linux::parse_nested_probe(&stdout) {
            Some(probe) if probe.nested_ok => Ok(linux::NestedSandbox::Works),
            Some(probe) => Ok(linux::NestedSandbox::Blocked { label: probe.label }),
            None => Err(linux::check_failed("it did not finish")),
        }
    }

    /// Runs the proof inside the job's jail and returns what it printed. The host makes what the
    /// proof tries to reach, and looks afterwards that nothing was written.
    #[cfg(target_os = "linux")]
    async fn prove(&self, jail: &Jail) -> Result<String, SandboxError> {
        create_private(&self.layout.backend)
            .map_err(|error| linux::check_failed(&format!("it cannot be set up: {error}")))?;
        let canaries = linux::Canaries::make(&self.layout.backend, &jail.project)
            .map_err(|error| linux::check_failed(&format!("it cannot be set up: {error}")))?;
        let args = vec![
            "sh".into(),
            canaries.outside.clone().into_os_string(),
            canaries.secret.clone().into_os_string(),
        ];
        let stdout = self.run_inside(jail, linux::PROOF, args).await?;
        if canaries.written() {
            return Err(linux::check_failed(
                "a write outside the allowed folders reached the disk",
            ));
        }
        Ok(stdout)
    }

    #[cfg(target_os = "linux")]
    async fn run_inside(
        &self,
        jail: &Jail,
        script: &str,
        args: Vec<std::ffi::OsString>,
    ) -> Result<String, SandboxError> {
        let mut all = vec!["-c".into(), script.into()];
        all.extend(args);
        let probe = ProcessSpec {
            program: PathBuf::from("/bin/sh"),
            args: all,
            cwd: jail.project.clone(),
            env_set: std::collections::BTreeMap::from([(
                "PATH".to_owned(),
                "/usr/bin:/bin".to_owned(),
            )]),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        };
        // The lease in `wrapped` lives until the program has ended.
        let wrapped = self.wrap_with(probe, jail, false, None).await?;
        let mut command = tokio::process::Command::new(&wrapped.program);
        command.args(&wrapped.args).current_dir(&wrapped.cwd).env_clear().envs(&wrapped.env_set);
        linux::run_bounded(command, linux::CHECK_LIMIT).await
    }

    async fn wrap_with(
        &self,
        spec: ProcessSpec,
        jail: &Jail,
        own_terminal: bool,
        notes: Option<HostNotes>,
    ) -> Result<Wrapped, SandboxError> {
        self.wrap_checked(spec, jail, own_terminal, notes, false).await
    }

    /// `required`: the program may only start inside the jail, so a sandbox that is off refuses it
    /// instead of handing it back as it is. The setting is read once.
    async fn wrap_checked(
        &self,
        mut spec: ProcessSpec,
        jail: &Jail,
        own_terminal: bool,
        notes: Option<HostNotes>,
        required: bool,
    ) -> Result<Wrapped, SandboxError> {
        if self.setting() == Setting::Off {
            if required {
                return Err(SandboxError::Refused(NOT_WRAPPED.into()));
            }
            return Ok(Wrapped { spec, lease: Lease::none() });
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut jail = jail.clone();
        // The `service` level: a relay outside the sandbox, and a forwarder inside it that starts the
        // program. Without a forwarder the level is refused, never replaced by a wider network.
        #[cfg(unix)]
        let relay = if jail.network == Network::Service {
            let Some(forwarder) = self.relay.forwarder.clone() else {
                return Err(SandboxError::Unavailable {
                    why: "the service network level has no relay forwarder".to_owned(),
                    fix: "start the backend with its relay forwarder, or choose the network level off".to_owned(),
                });
            };
            let forwarder =
                std::fs::canonicalize(&forwarder).map_err(|error| SandboxError::Unavailable {
                    why: format!(
                        "the relay forwarder {} cannot be read: {error}",
                        forwarder.display()
                    ),
                    fix: "reinstall YukiOshi Code, or choose the network level off".to_owned(),
                })?;
            let started = self.start_relay(jail.agent, notes)?;
            jail.relay =
                Some(RelayEnd { socket: started.socket().to_path_buf(), port: started.port() });
            Some((started, forwarder))
        } else {
            None
        };
        #[cfg(not(any(unix, windows)))]
        let _ = notes;
        #[cfg(not(unix))]
        if jail.network == Network::Service {
            return Err(SandboxError::Unavailable {
                why: "the service network level is not available on this system yet".to_owned(),
                fix: "choose the network level off or full for this program".to_owned(),
            });
        }
        // Resolving and claiming happen under the ledger's lock, so that no other job can release
        // a placeholder between the moment this job finds it and the moment it holds it.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let (mut profile, mut lease) = {
            let mut users = self.ledger.lock();
            let mut placed = Placed::default();
            let mut homes = self.homes.clone();
            homes.also_hidden.extend(self.hidden_also.folders());
            let profile = match resolve(&self.layout, &jail, &homes, &mut placed) {
                Ok(profile) => profile,
                Err(error) => {
                    for created in placed.created.iter().rev() {
                        remove_placeholder(created);
                    }
                    return Err(error);
                }
            };
            let lease = Lease::claim(&self.ledger, &mut users, &placed);
            (profile, lease)
        };
        profile.own_terminal = own_terminal;
        // The program itself must stay readable, even when it sits in a hidden folder such as the
        // backend's own (a test's fake agent does).
        if let Ok(program) = std::fs::canonicalize(&spec.program) {
            profile.roots.push(Root { path: program, kind: TargetKind::File, writable: false });
        }
        #[cfg(unix)]
        if let Some((started, forwarder)) = relay {
            profile.roots.push(Root {
                path: forwarder.clone(),
                kind: TargetKind::File,
                writable: false,
            });
            let socket = started.socket().as_os_str().to_owned();
            let program = std::mem::replace(&mut spec.program, forwarder);
            let mut args = vec![
                OsString::from("--relay-forward"),
                OsString::from(started.port().to_string()),
                socket,
                OsString::from("--"),
                program.into_os_string(),
            ];
            args.append(&mut spec.args);
            spec.args = args;
            // The program reaches the relay through the forwarder's loopback port, and through no
            // other proxy: NO_PROXY is set empty so that nothing is excluded from it.
            let proxy = format!("http://127.0.0.1:{}", started.port());
            for name in
                ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "all_proxy"]
            {
                spec.env_set.insert(name.to_owned(), proxy.clone());
            }
            for name in ["NO_PROXY", "no_proxy"] {
                spec.env_set.insert(name.to_owned(), String::new());
            }
            lease.keep(started);
        }
        // A job with its own terminal starts its program through the job helper, the backend's own binary
        // in its hidden helper mode. It is the outermost step, so the helper sets the default Ctrl-C
        // disposition before the forwarder (or the program) starts. Without the helper the job is refused.
        #[cfg(target_os = "linux")]
        if own_terminal {
            let Some(helper) = self.relay.forwarder.clone() else {
                return Err(SandboxError::Unavailable {
                    why: "the job helper of the backend is not available, so a job with its own terminal cannot start".to_owned(),
                    fix: "reinstall YukiOshi Code, then start the job again; the job is not started without its helper".to_owned(),
                });
            };
            let helper = std::fs::canonicalize(&helper).map_err(|error| SandboxError::Unavailable {
                why: format!("the job helper {} cannot be read: {error}", helper.display()),
                fix: "reinstall YukiOshi Code, then start the job again; the job is not started without its helper".to_owned(),
            })?;
            if !profile.roots.iter().any(|root| root.path == helper) {
                profile.roots.push(Root {
                    path: helper.clone(),
                    kind: TargetKind::File,
                    writable: false,
                });
            }
            let ProcessSpec { program, args, cwd, env_set, env_remove, env_keep } = spec;
            let mut helped = vec![OsString::from(JOB_HELPER_ARG), program.into_os_string()];
            helped.extend(args);
            spec =
                ProcessSpec { program: helper, args: helped, cwd, env_set, env_remove, env_keep };
        }
        // A commit needs an identity, and the user's git configuration is not in the job's home. Only
        // the name and the address are passed, as the git variables a commit reads; the rest of the
        // configuration (credentials, helpers, aliases) stays out.
        for (variable, key) in [
            ("GIT_AUTHOR_NAME", "user.name"),
            ("GIT_COMMITTER_NAME", "user.name"),
            ("GIT_AUTHOR_EMAIL", "user.email"),
            ("GIT_COMMITTER_EMAIL", "user.email"),
        ] {
            if !spec.env_set.contains_key(variable)
                && let Some(value) = user_git_value(key)
            {
                spec.env_set.insert(variable.to_owned(), value);
            }
        }
        // The agent's database goes into its state folder, which the profile made writable above.
        if let Some(folder) = jail.agent.state_folder(&self.layout.backend) {
            let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
            // Windows gives canonical paths a `\\?\` prefix that programs may not take.
            #[cfg(windows)]
            let folder = crate::plan::plain_path(&folder);
            for (name, value) in jail.agent.state_env(&folder) {
                spec.env_set.insert(name.to_string(), value);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let temp = crate::jobtemp::give(&std::env::temp_dir(), &mut profile, &mut spec)
                .map_err(|error| SandboxError::Unavailable {
                    why: format!("the job's temporary folder cannot be created: {error}"),
                    fix: "check the disk and TMPDIR, then start the job again".to_owned(),
                })?;
            lease.keep_temp(temp);
        }
        #[cfg(windows)]
        let spec = self.wrap_windows(&profile, spec, jail.endpoint.as_deref(), notes.as_ref())?;
        #[cfg(not(windows))]
        let spec = platform::wrap(&profile, spec, &self.tool_dirs, &self.layout.backend).await?;
        Ok(Wrapped { spec, lease })
    }

    /// Hands the program to the Windows launcher, with the job's plan. Without the launcher, or if
    /// the plan cannot be made, the program does not start.
    #[cfg(windows)]
    fn wrap_windows(
        &self,
        profile: &Profile,
        spec: ProcessSpec,
        endpoint: Option<&std::path::Path>,
        notes: Option<&HostNotes>,
    ) -> Result<ProcessSpec, SandboxError> {
        let Some(options) = &self.windows else {
            return Err(windows_not_turned_on());
        };
        crate::windows::wrap(options, profile, spec, &self.layout.backend, endpoint, notes)
    }
}

/// One value of the user's global git configuration, or None when git does not give one.
fn user_git_value(key: &str) -> Option<String> {
    let git = find_git(&system_dirs())?;
    let output = std::process::Command::new(git)
        .args(["config", "--global", "--get", key])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !value.is_empty()).then_some(value)
}

/// The git program in the given folders, first match wins. Windows searches the working folder
/// before the PATH, so the program is named by its folder here, never by its bare name.
fn find_git(dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    dirs.iter().map(|dir| dir.join(name)).find(|candidate| candidate.is_file())
}

/// The folders where the sandbox tools are looked for: the system folders and the PATH. The
/// project is never searched, so a file planted in it cannot stand in for a tool.
fn system_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        ["/usr/bin", "/usr/sbin", "/bin", "/usr/local/bin"].iter().map(PathBuf::from).collect();
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path).filter(|dir| dir.is_absolute()));
    }
    dirs
}

#[cfg(target_os = "linux")]
use crate::linux as platform;
#[cfg(target_os = "macos")]
use crate::macos as platform;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use crate::unsupported as platform;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_is_only_looked_for_in_the_given_folders() {
        let folder = std::env::temp_dir().join(format!("find-git-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        std::fs::write(folder.join(name), "").unwrap();
        assert_eq!(find_git(std::slice::from_ref(&folder)), Some(folder.join(name)));
        assert_eq!(find_git(&[PathBuf::from("/nonexistent-yukioshi-dir")]), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The job tools folder and the relays folder made for the first job are private, whatever the umask.
    #[cfg(unix)]
    #[test]
    fn the_job_tools_folders_are_made_private_when_the_first_relay_starts() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let job_tools = dir.path().join("jobs");
        let layout = Layout {
            home: dir.path().join("home"),
            backend: dir.path().join("backend"),
            job_tools: job_tools.clone(),
        };
        let sandbox = Sandbox::new(Setting::On, layout);
        let _relay = sandbox.start_relay(Agent::Claude, None).expect("a relay starts");
        for folder in [job_tools.clone(), job_tools.join("relays")] {
            let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{} is open to other users: {mode:o}", folder.display());
        }
    }

    #[test]
    fn a_windows_job_is_refused_with_the_start_option_named() {
        let SandboxError::Unavailable { why, fix } = windows_not_turned_on() else {
            panic!("refused as unavailable");
        };
        assert!(why.contains("not turned on"), "{why}");
        assert!(fix.contains("--windows-sandbox on"), "{fix}");
        // The fix is a sentence of its own: it starts with the step, as a user reads it.
        assert!(
            fix.starts_with("Start yukioshi-agentd with --windows-sandbox on"),
            "the fix must name the program and the option: {fix}"
        );
        assert!(fix.contains("yukioshi-sandbox-windows.exe"), "{fix}");
        assert!(fix.contains("not started"), "{fix}");
    }

    #[test]
    fn a_missing_launcher_names_the_file_and_the_repair() {
        let launcher = std::path::Path::new("/opt/yukioshi/yukioshi-sandbox-windows.exe");
        let SandboxError::Unavailable { why, fix } = windows_launcher_missing(launcher) else {
            panic!("refused as unavailable");
        };
        assert!(why.contains("/opt/yukioshi/yukioshi-sandbox-windows.exe"), "{why}");
        assert!(why.contains("missing"), "{why}");
        assert!(fix.contains("reinstall"), "{fix}");
        assert!(fix.contains("not started"), "{fix}");
    }

    #[test]
    fn the_windows_sandbox_is_off_unless_it_is_turned_on() {
        let layout = Layout {
            home: PathBuf::from("/home/user"),
            backend: PathBuf::from("/data"),
            job_tools: PathBuf::from("/data-jobs"),
        };
        let sandbox = Sandbox::new(Setting::On, layout);
        assert!(sandbox.windows.is_none());
        let on = sandbox.with_windows(WindowsOptions { launcher: PathBuf::from("/x/launcher") });
        assert!(on.windows.is_some());
    }

    /// A host that accepts one connection, so that a CONNECT to it is answered with 200.
    #[cfg(unix)]
    fn accepting_host() -> std::net::SocketAddr {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut buffer = [0u8; 64];
            while matches!(stream.read(&mut buffer), Ok(n) if n > 0) {}
        });
        address
    }

    /// Asks a relay for a tunnel to `host` and returns the status line it answers with.
    #[cfg(unix)]
    fn connect_status(relay: &Relay, host: &str) -> String {
        use std::io::{Read, Write};
        let mut client = std::os::unix::net::UnixStream::connect(relay.socket()).unwrap();
        client.write_all(format!("CONNECT {host}:443 HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
        let mut answer = [0u8; 12];
        client.read_exact(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[cfg(unix)]
    fn sandbox_with_hosts(dir: &std::path::Path, address: std::net::SocketAddr) -> Sandbox {
        let layout = Layout {
            home: dir.join("home"),
            backend: dir.join("backend"),
            job_tools: dir.join("jobs"),
        };
        Sandbox::new(Setting::On, layout).with_relay_options(RelayOptions {
            hosts: Vec::new(),
            names: HashMap::from([("user.example.net".to_owned(), address)]),
            ..RelayOptions::default()
        })
    }

    /// Dropping a user host from the settings stops the relay that is already running, at once.
    #[cfg(unix)]
    #[test]
    fn a_user_host_the_user_drops_stops_a_running_relay_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let sandbox = sandbox_with_hosts(dir.path(), accepting_host());
        sandbox.set_allowed_hosts(vec!["user.example.net".into()]);
        let running = sandbox.start_relay(Agent::Claude, None).unwrap();
        assert!(connect_status(&running, "user.example.net").starts_with("HTTP/1.1 200"));
        sandbox.set_allowed_hosts(Vec::new());
        assert!(connect_status(&running, "user.example.net").starts_with("HTTP/1.1 403"));
    }

    /// Adding a user host does not reach a relay that runs already; the next relay admits it.
    #[cfg(unix)]
    #[test]
    fn a_user_host_the_user_adds_reaches_only_the_next_relay() {
        let dir = tempfile::tempdir().unwrap();
        let sandbox = sandbox_with_hosts(dir.path(), accepting_host());
        let running = sandbox.start_relay(Agent::Claude, None).unwrap();
        sandbox.set_allowed_hosts(vec!["user.example.net".into()]);
        assert!(connect_status(&running, "user.example.net").starts_with("HTTP/1.1 403"));
        let next = sandbox.start_relay(Agent::Claude, None).unwrap();
        assert!(connect_status(&next, "user.example.net").starts_with("HTTP/1.1 200"));
    }

    /// The sandbox switch is one value for every clone: a clone sees the setting the other one set.
    #[test]
    fn the_setting_is_shared_by_every_clone_of_the_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout {
            home: dir.path().join("home"),
            backend: dir.path().join("backend"),
            job_tools: dir.path().join("jobs"),
        };
        let sandbox = Sandbox::new(Setting::On, layout);
        let clone = sandbox.clone();
        sandbox.set_setting(Setting::Off);
        assert_eq!(clone.setting(), Setting::Off);
        assert!(!clone.enforces(), "a program started now is not sandboxed");
        clone.set_setting(Setting::On);
        assert_eq!(sandbox.setting(), Setting::On);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod proof_tests {
    use yukioshi_agent_protocol::Access;

    use super::*;

    /// The proof holds inside the very jail of a job, for every network level that needs no relay.
    #[tokio::test]
    async fn the_proof_holds_inside_the_jail_of_a_job() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for folder in ["home", "project", "jobs"] {
            std::fs::create_dir(root.join(folder)).unwrap();
        }
        let layout = Layout {
            home: root.join("home"),
            backend: root.join("backend"),
            job_tools: root.join("jobs"),
        };
        let sandbox = Sandbox::new(Setting::On, layout).with_homes(Homes::default());
        for (access, network) in
            [(Access::Project, Network::Off), (Access::ReadOnly, Network::Full)]
        {
            let jail = Jail {
                agent: Agent::Claude,
                project: root.join("project"),
                access,
                network,
                endpoint: None,
                relay: None,
            };
            let printed = sandbox.prove(&jail).await.expect("the proof runs");
            linux::parse_proof(&printed, network)
                .unwrap_or_else(|why| panic!("{access:?} {network:?}: {why}: {printed}"));
        }
    }
}

#[cfg(test)]
mod start_tests {
    use yukioshi_agent_protocol::{Access, AgentKind};

    use super::*;

    fn sandbox(root: &Path, setting: Setting) -> (Sandbox, ProcessSpec, SandboxPlan) {
        for folder in ["home", "project", "jobs"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let layout = Layout {
            home: root.join("home"),
            backend: root.join("backend"),
            job_tools: root.join("jobs"),
        };
        let spec = ProcessSpec {
            program: std::env::current_exe().unwrap(),
            args: Vec::new(),
            cwd: root.join("project"),
            env_set: Default::default(),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        };
        let plan = SandboxPlan {
            agent: AgentKind::Claude,
            access: Access::Project,
            network: Network::Off,
            isolation: Default::default(),
            endpoint: None,
            notes: None,
            outer_required: true,
        };
        (Sandbox::new(setting, layout).with_homes(Homes::default()), spec, plan)
    }

    #[tokio::test]
    async fn a_setting_switched_off_after_the_decision_refuses_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let (sandbox, spec, plan) = sandbox(dir.path(), Setting::On);
        sandbox.set_setting(Setting::Off);
        assert!(sandbox.wrap_plan(spec, &plan).await.is_err(), "it would run with no sandbox");
    }

    #[tokio::test]
    async fn both_demanded_after_the_decision_refuses_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let (sandbox, spec, plan) = sandbox(dir.path(), Setting::On);
        sandbox.set_require_agent_sandbox(true);
        assert!(sandbox.wrap_plan(spec, &plan).await.is_err());
        assert!(still_only_outer(AgentSandbox::OnlyOuter, true).is_err());
        assert!(still_only_outer(AgentSandbox::Keep, false).is_err());
        assert!(still_only_outer(AgentSandbox::OnlyOuter, false).is_ok());
    }
}
