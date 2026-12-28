//! Connects the optional agent VM (crate `yukioshi-agent-vm`) to the backend.
//!
//! A job runs in the VM when its plan says `Docker`, or when the user's own `--agent-vm` start
//! option chose the VM for every background job. The VM never falls back: when it is off, missing
//! or failing, the job fails with a message that says the next step, and the user decides. Nothing
//! is pulled, installed or built here. The plan of the crate says what would be downloaded.

use std::{path::PathBuf, sync::Arc, time::Duration};

// Only the relay and its folders, which run on Unix, need these.
#[cfg(unix)]
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use async_trait::async_trait;
use yukioshi_agent_protocol::{
    AgentError, AgentKind, AgentSandbox, ChildControl, ChildIo, ExitInfo, Isolation, NOT_WRAPPED,
    Network, ProcessSpec, SandboxPlan, Spawner,
};
use yukioshi_agent_sandbox::HiddenFolders;
#[cfg(unix)]
use yukioshi_agent_sandbox::{Agent, Relay, RelayConfig};
use yukioshi_agent_vm as vm;

/// The relay of a `service` job. The relay runs on Unix only: elsewhere no relay exists, and a
/// `service` job in the VM is refused before anything starts.
#[cfg(unix)]
type RelayHandle = Relay;
#[cfg(not(unix))]
type RelayHandle = ();

/// The user's choice of the VM, from the start options: the engine and the image it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmChoice {
    pub engine: vm::EngineKind,
    pub image: String,
}

/// The longest one job may run in the VM before its container is stopped.
const TIME_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
/// Time a stopped container has to end on its own before it is killed.
const GRACE: Duration = Duration::from_secs(10);

/// What a program outside a job gets while the VM is on: no run on this computer, since the VM
/// runs jobs only and nothing falls back to the host.
const NOT_A_JOB: &str = "a program that is not a job does not run on this computer while the \
    agent VM is turned on: the VM runs jobs only, and nothing falls back to the host. Ask the \
    user: turn the VM off to run it, or run it as a job";

/// A job of an agent whose program the user set with `--program`. The VM starts the bare name of
/// the agent inside the image, which is not the program the user chose, so the job stops here.
const OWN_PROGRAM: &str = "this job's agent has a program of its own (--program), and the agent VM \
    starts each agent by its bare name inside the image, so the job is refused in the VM. Ask the \
    user: remove --program for this agent, or turn the VM off to run its jobs in the agent sandbox. \
    Nothing runs on the host instead";

const OFF: &str = "this job asks for the Docker VM, but the agent VM is off. Ask the user: turn it on \
    with --agent-vm docker and --vm-image in the settings, or run the job in the agent sandbox. \
    Nothing runs without the protection it asks for";

/// What the backend can do with the VM now.
enum State {
    /// The user did not choose the VM.
    Off,
    Ready {
        vm: Arc<vm::VmSpawner>,
        offer: String,
    },
    /// The user chose the VM, but it cannot run now. The message says the next step.
    Unusable(String),
}

/// The VM as the backend sees it. Built once at start.
pub struct Connection {
    state: State,
    /// Whether every background job runs in the VM, by the user's start option.
    all_jobs: bool,
    /// The extra hosts the user allowed (`allow_hosts`), added to the service hosts of the relay.
    /// Read by the relay only, which runs on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    allow_hosts: Vec<String>,
    /// The agents whose program the user set with `--program`. The VM starts every agent by its
    /// bare name inside the image, so a job of such an agent is refused in the VM, not run instead.
    own_programs: Vec<AgentKind>,
}

impl Connection {
    /// Whether the user turned the VM on for every job, not only the jobs that ask for it.
    pub fn runs_every_job(&self) -> bool {
        self.all_jobs
    }

    /// The connection for the user's choice. Looks at the engine and the image; pulls nothing.
    pub async fn connect(choice: Option<VmChoice>, allow_hosts: Vec<String>) -> Connection {
        let Some(choice) = choice else {
            return Connection {
                state: State::Off,
                all_jobs: false,
                allow_hosts,
                own_programs: Vec::new(),
            };
        };
        let state = match ready(&choice).await {
            Ok((spawner, offer)) => {
                if let Err(error) = spawner.sweep().await {
                    tracing::warn!(%error, "cannot remove the containers of a dead backend");
                }
                State::Ready { vm: Arc::new(spawner), offer }
            }
            Err(why) => State::Unusable(format!(
                "the agent VM is turned on, but {why}. Ask the user: install or start it as the \
                 plan shows, or turn the VM off to use the agent sandbox again. No job runs \
                 without the VM while it is on"
            )),
        };
        Connection { state, all_jobs: true, allow_hosts, own_programs: Vec::new() }
    }

    /// Records the agents whose program the user set with `--program`.
    pub fn with_own_programs(mut self, agents: Vec<AgentKind>) -> Connection {
        self.own_programs = agents;
        self
    }

    /// Gives the VM the folders that no job may see.
    pub fn with_hidden_folders(self, folders: HiddenFolders) -> Connection {
        if let State::Ready { vm, .. } = &self.state {
            vm.hide(folders);
        }
        self
    }

    /// Whether the job runs in the VM. A job asking for the VM is never sent to another sandbox.
    fn wants_vm(&self, plan: &SandboxPlan) -> bool {
        self.all_jobs || plan.isolation == Isolation::Docker
    }
}

/// The VM spawner for the user's choice, with the text of what would be downloaded. Errors name
/// the next step.
async fn ready(choice: &VmChoice) -> Result<(vm::VmSpawner, String), String> {
    let name = choice.engine.program_name();
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    let dirs = vm::search_dirs(&project);
    let detection = vm::detect(&dirs).await;
    let rootless = detection
        .engines
        .iter()
        .find(|engine| engine.kind == choice.engine)
        .is_some_and(|engine| engine.rootless);
    let home = crate::run::home_folder(cfg!(windows), |name| std::env::var_os(name))
        .ok_or("HOME is not set")?;
    let (uid, gid) = vm::owner_ids(&home).ok_or_else(|| {
        format!(
            "the owner of {} is unknown, so the files of the jobs cannot belong to the user",
            home.display()
        )
    })?;
    let engine_program = vm::find_in(&dirs, name)
        .ok_or_else(|| format!("{name}: not found in the PATH folders outside the project"))?;
    let offer: String = vm::plan(&detection, &choice.image, false)
        .iter()
        .filter(|step| step.downloads)
        .map(|step| format!("{} ({}): {}", step.title, step.argv.join(" "), step.note))
        .collect::<Vec<_>>()
        .join(" ");
    let forwarder = std::env::current_exe()
        .ok()
        .map(|program| vm::Forwarder { program, leading_args: vec!["--relay-forward".to_owned()] });
    let config = vm::VmConfig {
        engine: choice.engine,
        engine_program,
        image: choice.image.clone(),
        backend: std::process::id(),
        home,
        user: vm::UserMap::for_engine(choice.engine, rootless, uid, gid),
        limits: vm::Limits::default(),
        time_limit: TIME_LIMIT,
        grace: GRACE,
        isolation: vm::Isolation::Container,
        profile: Arc::new(profile_of),
        forwarder,
    };
    Ok((vm::VmSpawner::new(config), offer))
}

/// The program each agent starts inside the image, by its bare name, and nothing else. The
/// agent's own state folders are not mounted yet (see backend-vm.md).
fn profile_of(kind: AgentKind) -> vm::AgentProfile {
    let program = match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Antigravity => "agy",
        AgentKind::Opencode => "opencode",
    };
    vm::AgentProfile { program: program.to_owned(), state: Vec::new(), env: Vec::new() }
}

/// The spawner of the backend: jobs go to the sandbox spawner, or to the VM when the job or the
/// user's choice asks for it.
pub struct Routed {
    inner: Arc<dyn Spawner>,
    connection: Connection,
}

impl Routed {
    pub fn new(inner: Arc<dyn Spawner>, connection: Connection) -> Routed {
        Routed { inner, connection }
    }

    /// The relay of a `service` job in the VM. Its folder is made fresh under the job tools folder,
    /// because the relay needs a folder that does not exist yet. The relay lives as long as the
    /// child: it is returned with the child's handles.
    #[cfg(not(unix))]
    fn relay_for(&self, plan: &SandboxPlan) -> Result<Option<(PathBuf, RelayHandle)>, AgentError> {
        if plan.network == Network::Service {
            return Err(AgentError::Exited(
                "the service level in the agent VM is not built for this system yet. Ask the \
                 user: the job runs without the VM, or with network off"
                    .into(),
            ));
        }
        Ok(None)
    }

    #[cfg(unix)]
    fn relay_for(&self, plan: &SandboxPlan) -> Result<Option<(PathBuf, RelayHandle)>, AgentError> {
        if plan.network != Network::Service {
            return Ok(None);
        }
        let endpoint = plan.endpoint.as_ref().ok_or_else(|| {
            AgentError::Exited(
                "the service level in the agent VM needs the job's endpoint folder. Ask the user: \
                 the job runs without the VM, or with network off"
                    .into(),
            )
        })?;
        let parent = endpoint.parent().unwrap_or(endpoint).join("vm-relays");
        make_private(&parent).map_err(AgentError::Exited)?;
        let folder = parent.join(format!("{}-{}", std::process::id(), next_seq()));
        let mut hosts: Vec<String> = Agent::from_kind(plan.agent)
            .service_hosts()
            .iter()
            .map(|host| (*host).to_owned())
            .collect();
        hosts.extend(self.connection.allow_hosts.iter().cloned());
        let config = RelayConfig {
            hosts,
            user_hosts: None,
            names: Default::default(),
            log: Some(Arc::new(|line: String| eprintln!("yukioshi-agentd vm relay: {line}"))),
            notes: plan.notes.clone(),
        };
        let relay = Relay::start(&folder, config).map_err(|error| {
            AgentError::Exited(format!("cannot start the relay of the job: {error}"))
        })?;
        Ok(Some((folder, relay)))
    }
}

#[cfg(unix)]
fn next_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

#[cfg(unix)]
fn make_private(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(|error| format!("cannot make {}: {error}", path.display()))
}

/// Keeps the relay alive for as long as the child runs.
struct Held {
    inner: Arc<dyn ChildControl>,
    _relay: Option<RelayHandle>,
}

#[async_trait]
impl ChildControl for Held {
    fn pid(&self) -> Option<u32> {
        self.inner.pid()
    }

    fn stderr_tail(&self) -> String {
        self.inner.stderr_tail()
    }

    async fn wait(&self) -> ExitInfo {
        self.inner.wait().await
    }

    async fn stop(&self, grace: Duration) -> ExitInfo {
        self.inner.stop(grace).await
    }
}

#[async_trait]
impl Spawner for Routed {
    async fn agent_sandbox(
        &self,
        cwd: &std::path::Path,
        plan: &SandboxPlan,
    ) -> Result<AgentSandbox, AgentError> {
        // A job in the VM does not run in the host's sandbox, so nothing stops the agent's own.
        if self.connection.wants_vm(plan) {
            return Ok(AgentSandbox::Keep);
        }
        self.inner.agent_sandbox(cwd, plan).await
    }

    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        // A program outside a job (a version check, a one-off run) has no plan to route. While the
        // VM is chosen it is refused, never started on the host.
        if self.connection.all_jobs {
            return Err(AgentError::Exited(NOT_A_JOB.into()));
        }
        self.inner.spawn(spec).await
    }

    async fn spawn_for(
        &self,
        spec: ProcessSpec,
        plan: &SandboxPlan,
    ) -> Result<ChildIo, AgentError> {
        if !self.connection.wants_vm(plan) {
            return self.inner.spawn_for(spec, plan).await;
        }
        // The decision to turn the agent's sandbox off was about the host's jail, not the VM.
        if plan.outer_required {
            return Err(AgentError::Exited(NOT_WRAPPED.into()));
        }
        let (vm, offer) = match &self.connection.state {
            State::Off => return Err(AgentError::Exited(OFF.into())),
            State::Unusable(message) => return Err(AgentError::Exited(message.clone())),
            State::Ready { vm, offer } => (vm.clone(), offer.clone()),
        };
        if self.connection.own_programs.contains(&plan.agent) {
            return Err(AgentError::Exited(OWN_PROGRAM.into()));
        }
        // The check comes first, so that a missing image gets the download text of the plan.
        if let Err(error) = vm.check().await {
            return Err(match error {
                vm::VmError::ImageMissing { .. } => {
                    AgentError::Exited(format!("{error} Would be downloaded: {offer}"))
                }
                other => AgentError::Exited(other.to_string()),
            });
        }
        // The VM mounts only the folder of the relay for a `service` job: the relay socket is the
        // one way out, and the job tools folder is not shared with the container.
        let (job_plan, relay) = match self.relay_for(plan)? {
            Some((folder, relay)) => {
                (SandboxPlan { endpoint: Some(folder), ..plan.clone() }, Some(relay))
            }
            None => (plan.clone(), None),
        };
        let io = vm.spawn_for(spec, &job_plan).await?;
        Ok(ChildIo {
            stdin: io.stdin,
            stdout: io.stdout,
            control: Arc::new(Held { inner: io.control, _relay: relay }),
        })
    }

    fn enforces_sandbox(&self) -> bool {
        // While the VM is ready, every job runs in it, whatever the sandbox setting is.
        let vm_runs_jobs =
            self.connection.all_jobs && matches!(self.connection.state, State::Ready { .. });
        vm_runs_jobs || self.inner.enforces_sandbox()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::fs::PermissionsExt, sync::atomic::AtomicUsize};
    use yukioshi_agent_protocol::{Access, AgentError};

    /// Stands in for the sandbox spawner: it counts the jobs it is given and starts none.
    #[derive(Default)]
    struct Sandboxed {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl Spawner for Sandboxed {
        async fn spawn(&self, _spec: ProcessSpec) -> Result<ChildIo, AgentError> {
            Err(AgentError::Exited("not used".into()))
        }

        async fn spawn_for(
            &self,
            _spec: ProcessSpec,
            _plan: &SandboxPlan,
        ) -> Result<ChildIo, AgentError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(AgentError::Exited("the sandbox ran the job".into()))
        }
    }

    fn plan(isolation: Isolation, network: Network, endpoint: Option<PathBuf>) -> SandboxPlan {
        SandboxPlan {
            outer_required: false,
            agent: AgentKind::Claude,
            access: Access::Project,
            network,
            isolation,
            endpoint,
            notes: None,
        }
    }

    fn spec(project: &Path) -> ProcessSpec {
        ProcessSpec {
            program: PathBuf::from("/bin/true"),
            args: Vec::new(),
            cwd: project.to_path_buf(),
            env_set: Default::default(),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        }
    }

    /// A VM whose engine is the given program, with the same settings the backend uses.
    fn vm_at(engine_program: PathBuf, home: PathBuf) -> vm::VmSpawner {
        vm::VmSpawner::new(vm::VmConfig {
            engine: vm::EngineKind::Docker,
            engine_program,
            image: "yukioshi-test:none".into(),
            backend: std::process::id(),
            home,
            user: vm::UserMap::Direct { uid: 1000, gid: 1000 },
            limits: vm::Limits::default(),
            time_limit: TIME_LIMIT,
            grace: GRACE,
            isolation: vm::Isolation::Container,
            profile: Arc::new(profile_of),
            forwarder: Some(vm::Forwarder {
                program: PathBuf::from("/bin/true"),
                leading_args: vec!["--relay-forward".into()],
            }),
        })
    }

    /// An engine that answers every command with success: the image and the engine are "there".
    fn fake_engine(dir: &Path) -> PathBuf {
        let path = dir.join("docker");
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn routed(connection: Connection) -> (Routed, Arc<Sandboxed>) {
        let inner = Arc::new(Sandboxed::default());
        (Routed::new(inner.clone(), connection), inner)
    }

    fn connection(state: State, all_jobs: bool) -> Connection {
        Connection { state, all_jobs, allow_hosts: Vec::new(), own_programs: Vec::new() }
    }

    fn text(error: AgentError) -> String {
        error.to_string()
    }

    #[tokio::test]
    async fn a_job_asking_for_docker_is_refused_while_the_vm_is_off() {
        let project = tempfile::tempdir().unwrap();
        let (routed, inner) = routed(connection(State::Off, false));
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Docker, Network::Off, None))
            .await
            .err()
            .expect("the job is refused");
        assert!(text(error).contains("the agent VM is off"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0, "no job runs in the sandbox instead");
    }

    #[tokio::test]
    async fn a_sandbox_job_still_goes_to_the_sandbox() {
        let project = tempfile::tempdir().unwrap();
        let (routed, inner) = routed(connection(State::Off, false));
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Sandbox, Network::Service, None))
            .await
            .err()
            .expect("the test sandbox refuses");
        assert!(text(error).contains("the sandbox ran the job"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 1);
    }

    /// The user's choice of the VM for all jobs stays on when a job's own plan says sandbox: such a
    /// job goes to the VM too, and is refused there while the VM is off, never run in the sandbox.
    #[tokio::test]
    async fn a_sandbox_job_goes_to_the_vm_when_the_user_chose_it_for_all_jobs() {
        let project = tempfile::tempdir().unwrap();
        let (routed, inner) = routed(connection(State::Off, true));
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Sandbox, Network::Off, None))
            .await
            .err()
            .expect("the job is refused");
        assert!(text(error).contains("the agent VM is off"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0, "no job runs in the sandbox instead");
    }

    /// The agent's sandbox was turned off for the host's jail; the VM chosen since does not take it.
    #[tokio::test]
    async fn a_job_without_its_own_sandbox_never_goes_to_the_vm() {
        let project = tempfile::tempdir().unwrap();
        let (routed, inner) = routed(connection(State::Off, true));
        let mut plan = plan(Isolation::Sandbox, Network::Off, None);
        plan.outer_required = true;
        let error =
            routed.spawn_for(spec(project.path()), &plan).await.err().expect("the job is refused");
        assert!(text(error).contains("would not put it in YukiOshi's sandbox"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    /// A version check or a one-off run is not a job: while the VM is on it is refused, and the
    /// sandbox or the host is never asked to start it.
    #[tokio::test]
    async fn a_program_outside_a_job_is_refused_while_the_vm_is_on() {
        let project = tempfile::tempdir().unwrap();
        let state = State::Unusable("the docker engine is not running".into());
        let (routed, inner) = routed(connection(state, true));
        let error = routed.spawn(spec(project.path())).await.err().expect("refused");
        assert!(text(error).contains("does not run on this computer"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    /// A job of an agent whose program the user set is refused in the VM: the VM would start the
    /// bare name inside the image instead, so nothing runs in its place.
    #[tokio::test]
    async fn a_job_whose_agent_has_its_own_program_is_refused_in_the_vm() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let state = State::Ready {
            vm: Arc::new(vm_at(fake_engine(home.path()), home.path().to_path_buf())),
            offer: "offer".into(),
        };
        let connection = connection(state, false).with_own_programs(vec![AgentKind::Claude]);
        let (routed, inner) = routed(connection);
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Docker, Network::Off, None))
            .await
            .err()
            .expect("the job is refused");
        let message = text(error);
        assert!(message.contains("--program"), "{message}");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn the_vm_being_ready_counts_as_the_sandbox_for_every_job() {
        let home = tempfile::tempdir().unwrap();
        let engine = fake_engine(home.path());
        let vm = Arc::new(vm_at(engine, home.path().into()));
        let ready = State::Ready { vm, offer: String::new() };
        let (ready_routed, _) = routed(connection(ready, true));
        assert!(ready_routed.enforces_sandbox(), "the VM runs every job");
        let (off_routed, _) = routed(connection(State::Off, false));
        assert!(!off_routed.enforces_sandbox(), "no VM and no sandbox enforce nothing");
    }

    #[tokio::test]
    async fn an_unusable_vm_refuses_every_job_and_never_falls_back() {
        let project = tempfile::tempdir().unwrap();
        let state = State::Unusable("the docker engine is not running".into());
        let (routed, inner) = routed(connection(state, true));
        // Every job is routed to the VM once it is turned on, so a plain sandbox job is refused too.
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Sandbox, Network::Off, None))
            .await
            .err()
            .expect("the job is refused");
        assert!(text(error).contains("the docker engine is not running"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_missing_engine_is_refused_with_the_next_step() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let missing = home.path().join("no-such-docker");
        let state = State::Ready {
            vm: Arc::new(vm_at(missing, home.path().to_path_buf())),
            offer: String::new(),
        };
        let (routed, inner) = routed(connection(state, false));
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Docker, Network::Off, None))
            .await
            .err()
            .expect("the job is refused");
        let message = text(error);
        assert!(message.contains("is not installed or not running"), "{message}");
        assert!(message.contains("Ask the user"), "{message}");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_service_job_without_its_endpoint_folder_is_refused() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let engine = fake_engine(home.path());
        let state = State::Ready {
            vm: Arc::new(vm_at(engine, home.path().to_path_buf())),
            offer: String::new(),
        };
        let (routed, inner) = routed(connection(state, false));
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Docker, Network::Service, None))
            .await
            .err()
            .expect("the job is refused");
        assert!(text(error).contains("needs the job's endpoint folder"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_service_job_keeps_its_relay_for_as_long_as_the_child_runs() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let engine = fake_engine(home.path());
        let endpoint = home.path().join("jobs").join("job-1");
        std::fs::create_dir_all(&endpoint).unwrap();
        let state = State::Ready {
            vm: Arc::new(vm_at(engine, home.path().to_path_buf())),
            offer: String::new(),
        };
        let (routed, inner) = routed(connection(state, false));
        let io = match routed
            .spawn_for(
                spec(project.path()),
                &plan(Isolation::Docker, Network::Service, Some(endpoint.clone())),
            )
            .await
        {
            Ok(io) => io,
            Err(error) => panic!("the job starts in the fake VM: {error}"),
        };
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
        let relays = home.path().join("jobs").join("vm-relays");
        let folders: Vec<PathBuf> =
            std::fs::read_dir(&relays).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(folders.len(), 1, "one relay folder for the job");
        assert!(folders[0].join("relay.sock").exists());
        drop(io);
        assert!(!folders[0].exists(), "the relay ends with the child");
    }

    #[tokio::test]
    async fn a_missing_image_is_refused_with_the_download_text_of_the_plan() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        // The engine answers, but the image is not there.
        let engine = home.path().join("docker");
        std::fs::write(&engine, "#!/bin/sh\n[ \"$1\" = image ] && exit 1\nexit 0\n").unwrap();
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
        let offer =
            "Download the image yukioshi-test:none (docker pull yukioshi-test:none): Size unknown";
        let state = State::Ready {
            vm: Arc::new(vm_at(engine, home.path().to_path_buf())),
            offer: offer.into(),
        };
        let (routed, inner) = routed(connection(state, false));
        let error = routed
            .spawn_for(spec(project.path()), &plan(Isolation::Docker, Network::Off, None))
            .await
            .err()
            .expect("the job is refused");
        let message = text(error);
        assert!(message.contains("is not on this computer"), "{message}");
        assert!(message.contains(&format!("Would be downloaded: {offer}")), "{message}");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_agent_vm_start_options_are_read_and_bad_ones_refused() {
        let words = |list: &[&str]| -> Vec<OsString> {
            let mut all = vec!["--data-dir", "/var/tmp/yukioshi-test"];
            all.extend_from_slice(list);
            all.iter().map(OsString::from).collect()
        };
        let off = crate::options::parse(words(&[]).into_iter()).unwrap();
        assert!(matches!(off, crate::options::Command::Run(ref o) if o.vm.is_none()));
        let on = crate::options::parse(
            words(&["--agent-vm", "docker", "--vm-image", "redis:7"]).into_iter(),
        )
        .unwrap();
        assert!(matches!(on, crate::options::Command::Run(ref o)
            if o.vm == Some(VmChoice { engine: vm::EngineKind::Docker, image: "redis:7".into() })));
        assert!(crate::options::parse(words(&["--agent-vm", "docker"]).into_iter()).is_err());
        assert!(crate::options::parse(words(&["--vm-image", "redis:7"]).into_iter()).is_err());
        assert!(
            crate::options::parse(words(&["--agent-vm", "kvm", "--vm-image", "x"]).into_iter())
                .is_err()
        );
        assert!(
            crate::options::parse(
                words(&["--agent-vm", "podman", "--vm-image", "--pull=always"]).into_iter()
            )
            .is_err()
        );
    }
}
