//! Starts one agent job in a container and hands the supervisor the same handles it gets from a
//! plain process: input, output, stop, wait. It never falls back to another sandbox. When the VM
//! is not usable the job fails with a message, and the user decides what happens next.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use std::sync::OnceLock;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, timeout};
use yukioshi_agent_protocol::{
    Access, AgentError, AgentKind, ChildControl, ChildIo, ExitInfo, ProcessSpec, SandboxPlan,
    Spawner,
};
use yukioshi_agent_sandbox::{
    HiddenFolders, Homes, PROTECTED_GIT_NAMES, PROTECTED_PROJECT_NAMES, TargetKind,
    remove_placeholder, server_folders,
};

use crate::commands::{
    NAME_PREFIX, image_present_args, info_args, list_ours_args, network_create_args,
    network_remove_args, remove_args, stop_args,
};
use crate::detect::{output, output_within, owner_ids};
use crate::engine::EngineKind;
use crate::error::VmError;
use crate::home::{self, Home};
use crate::host::host_label;
use crate::mounts::{
    Mount, RELAY_SOCKET_NAME, StateRule, check_tree, refuse_server_folders, state_mounts,
    validate_mounts,
};
use crate::placeholders::{Hold, Placeholders, made as placeholder_made};
use crate::run::{
    Forwarder, Isolation, Limits, Network, RELAY_PORT, RESERVED_ENV, RunSpec, UserMap, client_env,
    create_args, start_args,
};
use crate::signin::{self, AgentHold, Busy};
use crate::sweep::{leftovers, parse_names, pid_alive};

/// The most stderr kept for error messages.
const STDERR_KEEP: usize = 8192;
/// Time the engine client gets to end after its container was stopped, before it is killed.
const KILL_MARGIN: Duration = Duration::from_secs(5);

/// What the connector knows about one agent: the program inside the image, the agent's own state
/// folders (built from the sandbox's rules) and the variables the agent needs.
pub struct AgentProfile {
    pub program: String,
    pub state: Vec<StateRule>,
    pub env: Vec<(String, String)>,
}

pub struct VmConfig {
    pub engine: EngineKind,
    pub engine_program: PathBuf,
    pub image: String,
    /// The backend's process id. Its containers carry it in their names.
    pub backend: u32,
    /// The user's home folder: the container's home is an empty folder in its place.
    pub home: PathBuf,
    pub user: UserMap,
    pub limits: Limits,
    /// The longest one job may run before its container is stopped.
    pub time_limit: Duration,
    /// Time a stopped container has to end on its own before it is killed.
    pub grace: Duration,
    /// Container or real virtual machine (libkrun) for every job of this VM.
    pub isolation: Isolation,
    pub profile: Arc<dyn Fn(AgentKind) -> AgentProfile + Send + Sync>,
    /// The relay forwarder mounted into `service` containers: the backend binary with its
    /// `--relay-forward` flag, the same program the sandbox runs. Without it the `service` level
    /// is not available and the job is refused.
    pub forwarder: Option<Forwarder>,
}

pub struct VmSpawner {
    config: VmConfig,
    seq: AtomicU64,
    placeholders: Arc<Placeholders>,
    /// The folders that clients named to be hidden.
    hidden: OnceLock<HiddenFolders>,
    /// The agents that have a job running now: one job per agent at a time.
    busy: Arc<Busy>,
    /// The label of this computer and process id space, on what jobs make and what the sweep lists.
    host: Option<String>,
    /// Test-only, see `for_signin_test`. None for every real spawner.
    signin_test_tag: Option<String>,
}

impl VmSpawner {
    pub fn new(config: VmConfig) -> VmSpawner {
        VmSpawner {
            config,
            seq: AtomicU64::new(0),
            placeholders: Arc::default(),
            hidden: OnceLock::new(),
            busy: Arc::default(),
            host: host_label(),
            signin_test_tag: None,
        }
    }

    /// Test-only: the sign-in volumes of this spawner get names with `tag` in them, which no
    /// user's volume has, so a test never touches a real volume. The connector never calls it.
    #[doc(hidden)]
    pub fn for_signin_test(mut self, tag: &str) -> VmSpawner {
        assert!(
            !tag.is_empty()
                && tag.len() <= 16
                && tag.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
            "a test tag is lower case letters and digits"
        );
        self.signin_test_tag = Some(tag.to_owned());
        self
    }

    /// Gives the spawner the list of folders that no job may see, which the sandbox uses too.
    pub fn hide(&self, folders: HiddenFolders) {
        // Set once, at the start of the backend: a second list would be a mistake of the caller.
        let _ = self.hidden.set(folders);
    }

    /// The folders of YukiOshi's local server, which no mount may show.
    fn server_folders(&self) -> Vec<PathBuf> {
        let mut homes = Homes::from_env();
        homes.also_hidden = self.hidden.get().map(HiddenFolders::folders).unwrap_or_default();
        server_folders(Some(&self.config.home), &homes)
    }

    /// Reads only: the engine must answer, and the image must already be on this computer.
    pub async fn check(&self) -> Result<(), VmError> {
        let cfg = &self.config;
        let engine = cfg.engine.program_name();
        if output(&cfg.engine_program, &info_args(cfg.engine)).await.is_none() {
            return Err(VmError::Missing {
                why: format!(
                    "the {engine} engine at {} is not installed or not running",
                    cfg.engine_program.display()
                ),
            });
        }
        if output(&cfg.engine_program, &image_present_args(&cfg.image)).await.is_none() {
            return Err(VmError::ImageMissing {
                image: cfg.image.clone(),
                pull: format!(
                    "Confirm the pull step of the plan, or run `{engine} pull {}` yourself.",
                    cfg.image
                ),
            });
        }
        Ok(())
    }

    /// Removes the containers that a dead backend left behind. Returns how many were removed.
    /// Call it once at start, before the first job.
    pub async fn sweep(&self) -> Result<usize, VmError> {
        let cfg = &self.config;
        // Without an identity, nothing can be told apart from another computer's.
        let Some(host) = &self.host else { return Ok(0) };
        let text = output(&cfg.engine_program, &list_ours_args(host))
            .await
            .ok_or_else(|| VmError::Engine("cannot list the containers of YukiOshi".into()))?;
        let gone = leftovers(&parse_names(&text), cfg.backend, pid_alive);
        for name in &gone {
            let _ = output(&cfg.engine_program, &remove_args(name)).await;
        }
        // Job HOME volumes of a dead backend. Removed by exact name and never forced: an engine
        // refuses a volume that a container still uses. The sign-in volumes are never listed here.
        let text = output(&cfg.engine_program, &home::list_args(host)).await.unwrap_or_default();
        let names: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        let homes = home::leftovers(&names, cfg.backend, pid_alive);
        let mut removed = gone.len();
        for name in &homes {
            removed += usize::from(self.remove_home(name).await);
        }
        Ok(removed)
    }

    /// Removes the home volume of a dead backend's job, after the sign-in in it is stored. A volume
    /// whose sign-in cannot be stored now is kept. Says whether it is gone.
    async fn remove_home(&self, name: &str) -> bool {
        let cfg = &self.config;
        let engine = &cfg.engine_program;
        let Ok(Some(found)) = signin::find(engine, name).await else {
            return false;
        };
        let label = found.pointer("/Labels/yukioshi.agent").and_then(serde_json::Value::as_str);
        let Some(agent) = ["claude", "codex"].into_iter().find(|agent| label == Some(*agent))
        else {
            // No sign-in is kept for other agents.
            return output(engine, &home::remove_args(name)).await.is_some();
        };
        let Some((owner, _)) = owner_ids(&cfg.home) else { return false };
        let sign_in = signin::volume_name(owner, agent, self.signin_test_tag.as_deref());
        match signin::for_job(engine, &sign_in, owner, agent).await {
            Ok(Some(sign_in)) => {
                let home = Home {
                    volume: name.to_owned(),
                    sign_in,
                    agent,
                    backend: cfg.backend,
                    image: cfg.image.clone(),
                    user: cfg.user,
                    host: self.host.clone(),
                };
                home.recover(engine).await
            }
            // The sign-in volume was removed: the user signed out.
            Ok(None) => output(engine, &home::remove_args(name)).await.is_some(),
            Err(error) => {
                eprintln!("the home volume {name} is kept: {error}");
                false
            }
        }
    }

    fn next_name(&self) -> String {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let nanos =
            SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        format!("{NAME_PREFIX}{}-{seq}-{nanos}", self.config.backend)
    }

    async fn start(&self, spec: ProcessSpec, plan: &SandboxPlan) -> Result<ChildIo, VmError> {
        let cfg = &self.config;
        let profile = (cfg.profile)(plan.agent);
        // The real folder: what is checked below is exactly what is mounted at the same path.
        let project =
            fs::canonicalize(&spec.cwd).ok().filter(|path| path.is_dir()).ok_or_else(|| {
                VmError::Refused(format!(
                    "the project folder {} is not a folder",
                    spec.cwd.display()
                ))
            })?;
        let args = spec
            .args
            .iter()
            .map(|arg| {
                arg.to_str()
                    .map(str::to_owned)
                    .ok_or_else(|| VmError::Refused("an argument is not valid text".into()))
            })
            .collect::<Result<Vec<String>, VmError>>()?;

        // The agent's sign-in volume is mounted only when it exists, passes the check and no
        // container uses it. Only jobs that use the volume run one at a time per agent; without a
        // volume there is nothing two jobs could break. Both are settled before a folder is checked.
        self.check().await?;
        let agent = signin::agent_name(plan.agent);
        let owner = owner_ids(&cfg.home)
            .ok_or_else(|| {
                VmError::Refused(format!("the owner of {} cannot be read", cfg.home.display()))
            })?
            .0;
        let volume = signin::volume_name(owner, agent, self.signin_test_tag.as_deref());
        let sign_in = signin::for_job(&cfg.engine_program, &volume, owner, agent).await?;
        // Taken after the look: of two jobs that both found the volume free, one is refused here.
        let agent_hold = sign_in.as_ref().map(|_| self.busy.take(agent)).transpose()?;

        let (mounts, hold) =
            job_mounts(&project, plan, &profile.state, &self.server_folders(), &self.placeholders)?;
        // What the folders are now, as checked. Compared again after `create` and after `start`.
        let seen = seen_of(&mounts)?;

        let mut env: BTreeMap<String, String> = profile.env.into_iter().collect();
        env.extend(spec.env_set);
        for name in &spec.env_keep {
            if let Ok(value) = std::env::var(name) {
                env.insert(name.clone(), value);
            }
        }

        let name = self.next_name();
        // With a sign-in, the job's HOME is a new volume of its own, seeded from the sign-in
        // volume (allowlisted files only) and stored back after the job. It is made below.
        let home = sign_in.as_ref().map(|sign_in| Home {
            volume: home::job_volume_name(&name),
            sign_in: sign_in.clone(),
            agent,
            backend: cfg.backend,
            image: cfg.image.clone(),
            user: cfg.user,
            host: self.host.clone(),
        });
        // The network level decides the route. `service` has no route at all; its one way out is
        // the job's relay socket, which the connector starts in the endpoint folder.
        let network = match plan.network {
            yukioshi_agent_protocol::Network::Off => Network::None,
            yukioshi_agent_protocol::Network::Service => {
                let endpoint = plan.endpoint.clone().ok_or_else(|| VmError::Missing {
                    why: "the service level needs the job's endpoint folder for its relay".into(),
                })?;
                let forwarder = cfg.forwarder.clone().ok_or_else(|| VmError::Missing {
                    why: "the relay forwarder is not configured, so the service level is off"
                        .into(),
                })?;
                for proxy in ["HTTPS_PROXY", "HTTP_PROXY"] {
                    env.insert(proxy.into(), format!("http://127.0.0.1:{RELAY_PORT}"));
                }
                Network::Relay { socket: endpoint.join(RELAY_SOCKET_NAME), forwarder }
            }
            yukioshi_agent_protocol::Network::Full => Network::Named(network_of(&name)),
        };
        // A job with full access gets a network of its own, created below, after validation.
        let job_network = match &network {
            Network::Named(network) => Some(network.clone()),
            _ => None,
        };
        let run = RunSpec {
            engine: cfg.engine,
            image: cfg.image.clone(),
            name: name.clone(),
            program: profile.program,
            args,
            workdir: project,
            home: cfg.home.clone(),
            mounts,
            env: env.into_iter().collect(),
            network,
            limits: cfg.limits,
            user: cfg.user,
            isolation: cfg.isolation,
            signin: home.as_ref().map(|home| home.volume.clone()),
            host: self.host.clone(),
        };
        let argv = create_args(&run)?;
        self.check().await?;

        // A job with network access gets a network of its own, which it is the only user of.
        // It is removed with the job, so no network is shared between jobs.
        if let Some(network) = &job_network {
            output(&cfg.engine_program, &network_create_args(network))
                .await
                .ok_or_else(|| VmError::Engine(format!("cannot create the network {network}")))?;
        }

        // The job's HOME is filled before the container exists; a failed fill removes its volume.
        if let Some(home) = &home {
            let filled = home.prepare(&cfg.engine_program).await;
            if let Err(error) = filled {
                discard(&cfg.engine_program, &name, job_network.as_deref(), None).await;
                return Err(error);
            }
        }

        // The container is made first and started after the folders are checked again. A folder
        // swapped in between is refused before the program runs.
        if output(&cfg.engine_program, &argv).await.is_none() {
            discard(&cfg.engine_program, &name, job_network.as_deref(), home.as_ref()).await;
            return Err(VmError::Engine(format!("cannot create the container {name}")));
        }
        if let Err(error) = check_seen(&seen) {
            discard(&cfg.engine_program, &name, job_network.as_deref(), home.as_ref()).await;
            return Err(error);
        }

        let own: Vec<(String, String)> = RESERVED_ENV
            .iter()
            .filter_map(|name| std::env::var(name).ok().map(|value| ((*name).to_owned(), value)))
            .collect();
        let mut command = Command::new(&cfg.engine_program);
        command
            .args(start_args(&name))
            .env_clear()
            .envs(client_env(&run, own))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                discard(&cfg.engine_program, &name, job_network.as_deref(), home.as_ref()).await;
                return Err(match error.kind() {
                    std::io::ErrorKind::NotFound => VmError::Missing {
                        why: format!(
                            "the engine program {} was not found",
                            cfg.engine_program.display()
                        ),
                    },
                    _ => VmError::Io(error),
                });
            }
        };

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        // The program has started, but no input has been handed over yet: the folders are
        // checked once more before the pipes go to the job.
        let ready = match (stdin, stdout) {
            (Some(stdin), Some(stdout)) => check_seen(&seen).map(|()| (stdin, stdout)),
            _ => Err(VmError::Engine("no input or output pipe to the container".into())),
        };
        let (stdin, stdout) = match ready {
            Ok(pipes) => pipes,
            Err(error) => {
                drop(child);
                discard(&cfg.engine_program, &name, job_network.as_deref(), home.as_ref()).await;
                return Err(error);
            }
        };
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(keep_tail(stderr, stderr_tail.clone()));
        }
        let pid = child.id();
        let (stop_tx, stop_rx) = mpsc::channel(4);
        let (exit_tx, exit_rx) = watch::channel::<Option<ExitInfo>>(None);
        let job = Job {
            engine: cfg.engine_program.clone(),
            name,
            network: job_network,
            time_limit: cfg.time_limit,
            grace: cfg.grace,
            _placeholders: hold,
            _agent: agent_hold,
            home,
        };
        tokio::spawn(supervise(child, job, stop_rx, exit_tx));

        Ok(ChildIo {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(VmChild { pid, stderr: stderr_tail, stop_tx, exit_rx }),
        })
    }
}

#[async_trait]
impl Spawner for VmSpawner {
    async fn spawn(&self, _spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        Err(AgentError::Unsupported("a process outside a job in the agent VM"))
    }

    async fn spawn_for(
        &self,
        spec: ProcessSpec,
        plan: &SandboxPlan,
    ) -> Result<ChildIo, AgentError> {
        self.start(spec, plan).await.map_err(AgentError::from)
    }
}

/// What one mounted folder is when it is checked: its device, its inode and whether it is a link.
type Identity = (u64, u64, bool);

#[cfg(unix)]
fn identity(path: &Path) -> Result<Identity, VmError> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|error| {
        VmError::Refused(format!("{} cannot be read again: {error}", path.display()))
    })?;
    Ok((meta.dev(), meta.ino(), meta.file_type().is_symlink()))
}

/// Windows has no inode numbers here; the swap check runs on Unix only.
#[cfg(not(unix))]
fn identity(path: &Path) -> Result<Identity, VmError> {
    fs::symlink_metadata(path).map(|meta| (0, 0, meta.file_type().is_symlink())).map_err(|error| {
        VmError::Refused(format!("{} cannot be read again: {error}", path.display()))
    })
}

/// The identity of every mounted folder, as checked.
fn seen_of(mounts: &[Mount]) -> Result<Vec<(PathBuf, Identity)>, VmError> {
    mounts.iter().map(|mount| Ok((mount.path.clone(), identity(&mount.path)?))).collect()
}

/// Refuses the job when a mounted folder is no longer the one that was checked: another folder,
/// or a link where a folder was.
fn check_seen(seen: &[(PathBuf, Identity)]) -> Result<(), VmError> {
    for (path, before) in seen {
        if identity(path)? != *before {
            return Err(VmError::Refused(format!(
                "{} changed after it was checked (another folder or a link now); the job is refused and its container removed",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Removes a container that was made for a refused job, and its network.
async fn discard(engine: &Path, name: &str, network: Option<&str>, home: Option<&Home>) {
    let _ = output(engine, &remove_args(name)).await;
    if let Some(network) = network {
        let _ = output(engine, &network_remove_args(network)).await;
    }
    // The job's HOME volume is removed without a copy back: the job never ran.
    if let Some(home) = home {
        let _ = output(engine, &home::remove_args(&home.volume)).await;
    }
}

/// What the watcher of one container needs to stop it and remove it.
struct Job {
    engine: PathBuf,
    name: String,
    network: Option<String>,
    time_limit: Duration,
    grace: Duration,
    /// Kept until the container is removed; dropping it removes the placeholders no job needs.
    _placeholders: Hold,
    /// The agent's place for one job: freed when the container is removed.
    _agent: Option<AgentHold>,
    /// The job's HOME: copied back to the sign-in volume after the container is removed.
    home: Option<Home>,
}

/// The mounts of one job, at the real paths they are checked at, and the placeholders the job
/// holds. `project` is already a real path. Every check runs before a placeholder is made, so a
/// refused job leaves nothing behind.
fn job_mounts(
    project: &Path,
    plan: &SandboxPlan,
    state: &[StateRule],
    server: &[PathBuf],
    placeholders: &Arc<Placeholders>,
) -> Result<(Vec<Mount>, Hold), VmError> {
    check_tree(project, None)?;
    let mut mounts =
        vec![Mount { path: project.to_path_buf(), writable: plan.access != Access::ReadOnly }];
    for mount in state_mounts(state, |path| path.exists()) {
        let path = real_path(&mount.path)?;
        if path.is_dir() {
            check_tree(&path, None)?;
        }
        mounts.push(Mount { path, writable: mount.writable });
    }
    // Only the `service` level gets the endpoint folder, where the relay socket is. The job tools
    // folder of any other job is never shared with the container.
    if let (yukioshi_agent_protocol::Network::Service, Some(endpoint)) =
        (plan.network, &plan.endpoint)
    {
        let endpoint = real_path(endpoint)?;
        check_tree(&endpoint, Some(&endpoint.join(RELAY_SOCKET_NAME)))?;
        mounts.push(Mount { path: endpoint, writable: true });
    }
    // The same check as the container's, on the same paths, before any placeholder is made.
    validate_mounts(&mounts, None)?;
    refuse_server_folders(&mounts, server)?;
    let (guards, hold) = guard_names(&protection_targets(project), placeholders)?;
    mounts.extend(guards);
    Ok((mounts, hold))
}

/// The real path of a mount: its link, if any, is followed here, so the path that is checked is
/// the path that is mounted. A path that is missing stays as it is.
fn real_path(path: &Path) -> Result<PathBuf, VmError> {
    match fs::canonicalize(path) {
        Ok(real) => Ok(real),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(VmError::Refused(format!("{} cannot be used: {error}", path.display()))),
    }
}

/// The names in a project that stay read-only, with the kind and whether a missing one is made:
/// the sandbox's own lists, for the project and for its git folder when it has one.
fn protection_targets(project: &Path) -> Vec<(PathBuf, TargetKind, bool)> {
    let mut targets: Vec<(PathBuf, TargetKind, bool)> = PROTECTED_PROJECT_NAMES
        .iter()
        .map(|name| {
            let path = project.join(name);
            let kind = if path.is_file() { TargetKind::File } else { TargetKind::Folder };
            (path, kind, true)
        })
        .collect();
    let git = project.join(".git");
    if fs::symlink_metadata(&git).is_ok_and(|meta| meta.file_type().is_dir()) {
        targets.extend(
            PROTECTED_GIT_NAMES.iter().map(|part| (git.join(part.name), part.kind, part.create)),
        );
    }
    targets
}

/// Read-only mounts of the protected names. A link at one is refused. A name that is missing is
/// made empty when the sandbox makes it too, and the job holds it. The ledger stays locked while
/// the names are looked at, so a placeholder is never removed between the check and the mount.
fn guard_names(
    targets: &[(PathBuf, TargetKind, bool)],
    placeholders: &Arc<Placeholders>,
) -> Result<(Vec<Mount>, Hold), VmError> {
    let mut users = placeholders.lock();
    // Every link is refused before anything is made, so a refused job leaves no placeholder.
    for (path, _, _) in targets {
        if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(VmError::Refused(format!(
                "{} is a link, and links are refused at the protected names of a project; \
                 replace it with a real file or folder, then start the job again",
                path.display()
            )));
        }
    }
    let mut made_now: Vec<PathBuf> = Vec::new();
    for (path, kind, create) in targets {
        if path.exists() || !create {
            continue;
        }
        let made = match kind {
            TargetKind::Folder => fs::create_dir(path),
            TargetKind::File => fs::write(path, ""),
        };
        if let Err(error) = made {
            for done in &made_now {
                remove_placeholder(done);
            }
            return Err(VmError::Io(error));
        }
        made_now.push(path.clone());
    }
    for path in &made_now {
        placeholder_made(&mut users, path.clone());
    }
    let mut mounts = Vec::new();
    let mut paths = Vec::new();
    for (path, _, create) in targets {
        if !path.exists() && !create {
            continue;
        }
        paths.push(path.clone());
        mounts.push(Mount { path: path.clone(), writable: false });
    }
    let hold = Hold::take(placeholders, &mut users, &paths);
    Ok((mounts, hold))
}

enum Outcome {
    Exited(Option<ExitStatus>),
    Stopped(Duration),
}

/// Waits for the engine client to end, or stops the container when asked or when the time limit
/// runs out. Removes the container in every case, so a crash leaves nothing behind.
async fn supervise(
    mut child: Child,
    job: Job,
    mut stop_rx: mpsc::Receiver<Duration>,
    exit_tx: watch::Sender<Option<ExitInfo>>,
) {
    let outcome = tokio::select! {
        status = child.wait() => Outcome::Exited(status.ok()),
        grace = stop_request(&mut stop_rx, job.time_limit, job.grace) => Outcome::Stopped(grace),
    };
    let status = match outcome {
        Outcome::Exited(status) => status,
        Outcome::Stopped(grace) => {
            let _ =
                output_within(&job.engine, &stop_args(&job.name, grace), grace + KILL_MARGIN).await;
            match timeout(grace + KILL_MARGIN, child.wait()).await {
                Ok(status) => status.ok(),
                Err(_) => {
                    let _ = child.start_kill();
                    child.wait().await.ok()
                }
            }
        }
    };
    let _ = output(&job.engine, &remove_args(&job.name)).await;
    if let Some(network) = &job.network {
        let _ = output(&job.engine, &network_remove_args(network)).await;
    }
    // Only now, with the container gone, is the job's HOME copied back and its volume removed.
    if let Some(home) = &job.home {
        home.finish(&job.engine).await;
    }
    exit_tx.send_replace(Some(status.map(exit_info).unwrap_or_default()));
}

/// Resolves to the grace period once a stop is asked for, or once the time limit is reached. A
/// dropped control counts as a stop, so a container never outlives its backend's handle.
async fn stop_request(
    stop_rx: &mut mpsc::Receiver<Duration>,
    time_limit: Duration,
    grace: Duration,
) -> Duration {
    tokio::select! {
        requested = stop_rx.recv() => requested.unwrap_or(grace),
        _ = sleep(time_limit) => grace,
    }
}

fn exit_info(status: ExitStatus) -> ExitInfo {
    ExitInfo { code: status.code(), signal: exit_signal(&status) }
}

#[cfg(unix)]
fn exit_signal(status: &ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(not(unix))]
fn exit_signal(_status: &ExitStatus) -> Option<i32> {
    None
}

/// The name of a job's own network, derived from its container's name.
fn network_of(container: &str) -> String {
    format!("yukioshi-net-{}", container.trim_start_matches(NAME_PREFIX))
}

/// Keeps the last bytes of stderr for error messages, and reads until the pipe closes.
async fn keep_tail(mut stderr: ChildStderr, tail: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0u8; 1024];
    while let Ok(read) = stderr.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        let mut kept = tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        kept.extend_from_slice(&chunk[..read]);
        if kept.len() > STDERR_KEEP {
            let excess = kept.len() - STDERR_KEEP;
            kept.drain(..excess);
        }
    }
}

/// The control the supervisor holds for one job.
struct VmChild {
    pid: Option<u32>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stop_tx: mpsc::Sender<Duration>,
    exit_rx: watch::Receiver<Option<ExitInfo>>,
}

#[async_trait]
impl ChildControl for VmChild {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn stderr_tail(&self) -> String {
        let kept = self.stderr.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        String::from_utf8_lossy(&kept).into_owned()
    }

    async fn wait(&self) -> ExitInfo {
        let mut rx = self.exit_rx.clone();
        match rx.wait_for(|info| info.is_some()).await {
            Ok(info) => (*info).clone().unwrap_or_default(),
            Err(_) => ExitInfo::default(),
        }
    }

    async fn stop(&self, grace: Duration) -> ExitInfo {
        let _ = self.stop_tx.send(grace).await;
        self.wait().await
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use yukioshi_agent_protocol::Network as PlanNetwork;

    fn plan(network: PlanNetwork, endpoint: Option<PathBuf>) -> SandboxPlan {
        SandboxPlan {
            outer_required: false,
            agent: AgentKind::Claude,
            access: Access::Project,
            network,
            isolation: yukioshi_agent_protocol::Isolation::Docker,
            endpoint,
            notes: None,
        }
    }

    fn job(project: &Path, plan: &SandboxPlan) -> Result<(Vec<Mount>, Hold), VmError> {
        job_mounts(project, plan, &[], &[], &Arc::default())
    }

    fn mounted(mounts: &[Mount], path: &Path) -> bool {
        mounts.iter().any(|mount| mount.path == path && !mount.writable)
    }

    #[test]
    fn a_missing_protected_name_is_made_empty_read_only_and_removed_when_the_job_ends() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        let placeholders: Arc<Placeholders> = Arc::default();
        let (mounts, hold) =
            job_mounts(&project, &plan(PlanNetwork::Off, None), &[], &[], &placeholders).unwrap();
        let claude = project.join(".claude");
        assert!(claude.is_dir(), "the missing name is made, so the job cannot create it");
        assert!(mounted(&mounts, &claude), "and it is mounted read-only");
        drop(hold);
        assert!(!claude.exists(), "the placeholder goes when the job ends");
    }

    #[test]
    fn a_placeholder_is_kept_while_another_job_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        let placeholders: Arc<Placeholders> = Arc::default();
        let plan = plan(PlanNetwork::Off, None);
        let (_, first) = job_mounts(&project, &plan, &[], &[], &placeholders).unwrap();
        let (_, second) = job_mounts(&project, &plan, &[], &[], &placeholders).unwrap();
        drop(first);
        assert!(project.join(".claude").exists(), "the second job still holds it");
        drop(second);
        assert!(!project.join(".claude").exists());
    }

    #[test]
    fn the_git_folder_gets_its_hooks_and_config_read_only_and_they_go_after() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir(project.join(".git")).unwrap();
        let (mounts, hold) = job(&project, &plan(PlanNetwork::Off, None)).unwrap();
        assert!(mounted(&mounts, &project.join(".git/hooks")));
        assert!(mounted(&mounts, &project.join(".git/config")));
        assert!(!project.join(".git/gitdir").exists(), "a file that the sandbox does not make");
        drop(hold);
        assert!(!project.join(".git/hooks").exists());
        assert!(!project.join(".git/config").exists());
    }

    #[test]
    fn a_link_at_a_protected_name_refuses_the_job_and_makes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), project.join(".claude")).unwrap();
        assert!(job(&project, &plan(PlanNetwork::Off, None)).is_err());
        assert!(!project.join(".envrc").exists(), "nothing is made when a link refuses the job");
    }

    #[test]
    fn the_job_tools_folder_is_never_mounted_unless_the_job_has_the_service_level() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        let tools = project.join("tools");
        fs::create_dir(&tools).unwrap();
        for network in [PlanNetwork::Off, PlanNetwork::Full] {
            let (mounts, _) = job(&project, &plan(network, Some(tools.clone()))).unwrap();
            assert!(
                mounts.iter().all(|mount| mount.path != tools),
                "{network:?} must not mount it"
            );
        }
        let (mounts, _) = job(&project, &plan(PlanNetwork::Service, Some(tools.clone()))).unwrap();
        assert!(mounts.iter().any(|mount| mount.path == tools), "the relay folder is mounted");
    }

    #[test]
    fn a_folder_with_a_socket_or_a_secret_store_inside_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        let _listener = UnixListener::bind(project.join("dev.sock")).unwrap();
        assert!(job(&project, &plan(PlanNetwork::Off, None)).is_err(), "a socket inside");
        fs::remove_file(project.join("dev.sock")).unwrap();
        fs::create_dir_all(project.join(".config/gcloud")).unwrap();
        assert!(job(&project, &plan(PlanNetwork::Off, None)).is_err(), "a gcloud store inside");
        fs::remove_dir_all(project.join(".config")).unwrap();
        fs::create_dir(project.join(".ssh")).unwrap();
        assert!(job(&project, &plan(PlanNetwork::Off, None)).is_err(), "an ssh folder inside");
    }

    #[test]
    fn the_relay_socket_of_a_service_job_is_the_one_socket_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        // The endpoint is the job tools folder, outside the project.
        let tools = tempfile::tempdir().unwrap();
        let endpoint = fs::canonicalize(tools.path()).unwrap().join("endpoint");
        fs::create_dir(&endpoint).unwrap();
        let _relay = UnixListener::bind(endpoint.join(RELAY_SOCKET_NAME)).unwrap();
        let plan = plan(PlanNetwork::Service, Some(endpoint.clone()));
        assert!(job_mounts(&project, &plan, &[], &[], &Arc::default()).is_ok());
        let other = UnixListener::bind(endpoint.join("other.sock")).unwrap();
        drop(other);
        assert!(job_mounts(&project, &plan, &[], &[], &Arc::default()).is_err());
    }

    #[test]
    fn a_link_is_mounted_at_the_folder_it_points_to_and_that_folder_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(dir.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(outside.path()).unwrap().join("home");
        fs::create_dir_all(home.join(".ssh")).unwrap();
        let link = project.join("state");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        let rule = StateRule { path: link.clone(), writable: true, except: Vec::new() };
        // The link points at a folder with a secret store in it: the job is refused.
        assert!(
            job_mounts(
                &project,
                &plan(PlanNetwork::Off, None),
                std::slice::from_ref(&rule),
                &[],
                &Arc::default()
            )
            .is_err()
        );
        fs::remove_dir(home.join(".ssh")).unwrap();
        let (mounts, _) =
            job_mounts(&project, &plan(PlanNetwork::Off, None), &[rule], &[], &Arc::default())
                .unwrap();
        assert!(mounts.iter().any(|mount| mount.path == home), "the real path is mounted");
        assert!(mounts.iter().all(|mount| mount.path != link), "never the link itself");
    }
}
