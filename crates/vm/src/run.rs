//! The `run` line of one agent job in the VM. Every safety setting of the VM is written here,
//! so a test can read the whole line. Nothing else in the crate adds a flag to a job.

use std::path::PathBuf;

use crate::commands::{LABEL, NAME_PREFIX};
use crate::engine::EngineKind;
use crate::error::VmError;
use crate::home::is_job_volume_name;
use crate::mounts::{Mount, RELAY_SOCKET_NAME, SIGNIN_TARGET, validate_mounts};
use crate::signin::is_volume_name;

/// Environment names the engine client needs to run. A job may not set them: it would change
/// which engine is used, or where the container's home is.
pub const RESERVED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "XDG_RUNTIME_DIR",
    "DOCKER_HOST",
    "DOCKER_CONFIG",
    "DOCKER_CONTEXT",
    "CONTAINER_HOST",
    "CONTAINER_CONNECTION",
];

/// The user the agent runs as inside the container, chosen so that the files it writes belong to
/// the user on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserMap {
    /// Podman: the user's own ids are kept inside the container (`--userns=keep-id`).
    KeepId { uid: u32, gid: u32 },
    /// Docker run by root on this computer: the user's ids are used directly.
    Direct { uid: u32, gid: u32 },
    /// Docker without administrator rights: the container's root is the user on this computer.
    RootlessRoot,
}

impl UserMap {
    pub fn for_engine(kind: EngineKind, rootless: bool, uid: u32, gid: u32) -> UserMap {
        match (kind, rootless) {
            (EngineKind::Podman, _) => UserMap::KeepId { uid, gid },
            (EngineKind::Docker, true) => UserMap::RootlessRoot,
            (EngineKind::Docker, false) => UserMap::Direct { uid, gid },
        }
    }
}

/// What runs the job. `Container` is a normal container (shares the host kernel). `RealVm` runs
/// it under libkrun through Podman's `krun` runtime: a virtual machine with its own kernel. Only
/// `RealVm` may be called a virtual machine to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    Container,
    RealVm,
}

impl Isolation {
    /// The words the program shows the user for this isolation.
    pub fn label(self) -> &'static str {
        match self {
            Isolation::Container => "container (shares this computer's kernel)",
            Isolation::RealVm => "real virtual machine (libkrun, own kernel)",
        }
    }
}

/// The port on the container's own loopback where the forwarder listens. The program is given
/// `http://127.0.0.1:<RELAY_PORT>` as its proxy. The container has no other network.
pub const RELAY_PORT: u16 = 3128;

/// The relay forwarder of a `service` container: a host program, mounted read-only as the
/// entrypoint, and the arguments that come before the port. The backend runs its own binary with
/// `--relay-forward` here, so the container and the sandbox run one implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forwarder {
    pub program: PathBuf,
    pub leading_args: Vec<String>,
}

/// Where the container's network goes. `None` is the default: no route at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Network {
    None,
    /// A network that the connector created for the job's full access (`full`). The name must
    /// start with `yukioshi-`.
    Named(String),
    /// The `service` level: no route at all, and one way out. The job's relay socket is mounted
    /// and a forwarder, mounted read-only, listens on the container's loopback and passes each
    /// connection to the socket. The forwarder starts the program as its child.
    Relay {
        socket: PathBuf,
        forwarder: Forwarder,
    },
}

/// The mounts of a run: the spec's own, plus the relay socket and the forwarder for `Relay`.
fn effective_mounts(spec: &RunSpec) -> Vec<Mount> {
    let mut mounts = spec.mounts.clone();
    if let Network::Relay { socket, forwarder } = &spec.network {
        mounts.push(Mount { path: socket.clone(), writable: true });
        mounts.push(Mount { path: forwarder.program.clone(), writable: false });
    }
    mounts
}

/// Limits of one container. Time is limited by the spawner, not by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub memory_mb: u64,
    pub cpus: u32,
    pub pids: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { memory_mb: 4096, cpus: 2, pids: 512 }
    }
}

#[derive(Debug, Clone)]
pub struct RunSpec {
    pub engine: EngineKind,
    pub image: String,
    /// The container's name. It must start with `NAME_PREFIX`.
    pub name: String,
    /// The program inside the image, by its name, such as `claude`. It is looked up in the image's PATH.
    pub program: String,
    pub args: Vec<String>,
    /// The project folder. It is mounted at the same path and is the working folder.
    pub workdir: PathBuf,
    /// The container's home folder: an empty writable temporary folder. The agent's own folders
    /// are mounted inside it at their real paths.
    pub home: PathBuf,
    pub mounts: Vec<Mount>,
    /// Environment of the agent. The values are given to the engine client, never on its command line.
    pub env: Vec<(String, String)>,
    pub network: Network,
    pub limits: Limits,
    pub user: UserMap,
    pub isolation: Isolation,
    /// The job's HOME volume, when the agent has a sign-in (see `home`). It is mounted at
    /// `SIGNIN_TARGET` and is the job's HOME; the name must be a job HOME or a sign-in volume name.
    pub signin: Option<String>,
    /// Where the container is made (see `host_label`), so that only a sweep from there removes it.
    pub host: Option<String>,
}

const TMP_OPTIONS: &str = "rw,nosuid,nodev";

/// The full argument list of `run` for a job, or the reason it is refused.
pub fn run_args(spec: &RunSpec) -> Result<Vec<String>, VmError> {
    check(spec)?;
    let mut args: Vec<String> = vec![
        "run".into(),
        "--interactive".into(),
        "--rm".into(),
        "--init".into(),
        "--pull=never".into(),
    ];
    let mut push = |flag: String| args.push(flag);

    push(format!("--name={}", spec.name));
    push(format!("--label={LABEL}"));
    if let Some(host) = &spec.host {
        push(format!("--label={host}"));
    }
    match &spec.network {
        // The forwarder is the entry point; it starts the program after it is listening.
        Network::Relay { forwarder, .. } => {
            push(format!("--entrypoint={}", forwarder.program.display()))
        }
        _ => push(format!("--entrypoint={}", spec.program)),
    }
    if spec.isolation == Isolation::RealVm {
        // Podman's runtime for libkrun: the job gets its own kernel inside a small virtual machine.
        push("--runtime=krun".into());
    }
    push(format!("--workdir={}", spec.workdir.display()));

    // The root filesystem is read-only; the only writable places are /tmp, the home folder (a
    // temporary folder, so nothing persists by accident) and the mounts below.
    push("--read-only".into());
    push("--tmpfs=/tmp:".to_owned() + TMP_OPTIONS + ",size=512m");
    push(format!("--tmpfs={}:{TMP_OPTIONS},size=1g", spec.home.display()));

    // No privilege of any kind: every capability dropped, no way to gain one.
    push("--cap-drop=ALL".into());
    push("--security-opt=no-new-privileges".into());

    push(format!("--pids-limit={}", spec.limits.pids));
    push(format!("--memory={}m", spec.limits.memory_mb));
    push(format!("--memory-swap={}m", spec.limits.memory_mb));
    push(format!("--cpus={}", spec.limits.cpus));

    match &spec.network {
        Network::None => push("--network=none".into()),
        Network::Named(name) => push(format!("--network={name}")),
        Network::Relay { .. } => push("--network=none".into()),
    }

    match spec.user {
        UserMap::KeepId { uid, gid } => {
            push(format!("--userns=keep-id:uid={uid},gid={gid}"));
            push(format!("--user={uid}:{gid}"));
        }
        UserMap::Direct { uid, gid } => push(format!("--user={uid}:{gid}")),
        UserMap::RootlessRoot => push("--user=0:0".into()),
    }

    // With a sign-in volume the job's home is the volume; without one, the temporary home.
    let home = match &spec.signin {
        Some(_) => SIGNIN_TARGET.into(),
        None => spec.home.display().to_string(),
    };
    push(format!("--env=HOME={home}"));
    for (name, _) in &spec.env {
        push(format!("--env={name}"));
    }

    // Shallow paths first, so that a mount below another one is laid over it.
    let mut mounts = effective_mounts(spec);
    mounts.sort_by_key(|mount| mount.path.components().count());
    for mount in &mounts {
        let path = mount.path.display();
        let readonly = if mount.writable { "" } else { ",readonly" };
        push(format!("--mount=type=bind,source={path},target={path}{readonly}"));
    }
    // The job's own sign-in volume, never a bind mount: the engine's copy-up is off, so the
    // volume's content is what the job sees and nothing of the image is written into it.
    if let Some(volume) = &spec.signin {
        push(format!("--mount=type=volume,source={volume},target={SIGNIN_TARGET},volume-nocopy"));
    }

    args.push(spec.image.clone());
    if let Network::Relay { socket, forwarder } = &spec.network {
        // Arguments of the forwarder: its own leading arguments, port, socket, --, then the
        // program and its arguments.
        args.extend(forwarder.leading_args.iter().cloned());
        args.extend([RELAY_PORT.to_string(), socket.display().to_string(), "--".into()]);
        args.push(spec.program.clone());
    }
    args.extend(spec.args.iter().cloned());
    Ok(args)
}

/// The engine's `create` line: the same container as `run_args`, made but not started. The
/// connector checks the mounted folders between this and `start_args`, so a folder swapped in
/// the meantime is seen before the program runs.
pub fn create_args(spec: &RunSpec) -> Result<Vec<String>, VmError> {
    let mut args = run_args(spec)?;
    args[0] = "create".into();
    Ok(args)
}

/// The engine's `start` line: starts the created container and attaches its input and output.
pub fn start_args(name: &str) -> Vec<String> {
    vec!["start".into(), "--attach".into(), "--interactive".into(), name.into()]
}

/// The environment of the engine client: its own few variables, then the agent's values. The
/// caller passes the client's own variables it wants to keep.
pub fn client_env(spec: &RunSpec, own: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut env = own;
    env.extend(spec.env.iter().cloned());
    env
}

fn check(spec: &RunSpec) -> Result<(), VmError> {
    let refused = |why: &str| Err(VmError::Refused(why.to_owned()));
    if !spec.name.starts_with(NAME_PREFIX)
        || spec.name.len() > 120
        || !spec.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return refused("the container name is not one of ours");
    }
    if spec.image.is_empty()
        || spec.image.starts_with('-')
        || spec.image.contains(char::is_whitespace)
    {
        return refused("the image name is not valid");
    }
    if spec.program.is_empty() || spec.program.contains(['/', ' ', '\0']) {
        return refused("the program must be a bare name inside the image");
    }
    if spec.args.iter().any(|arg| arg.contains('\0')) {
        return refused("an argument has a zero byte");
    }
    if !spec.workdir.is_absolute() || !spec.home.is_absolute() || spec.home.as_os_str() == "/" {
        return refused("the project and the home folder must be absolute paths");
    }
    if spec.workdir == spec.home {
        return refused("the project folder cannot be the home folder");
    }
    if !spec.mounts.iter().any(|mount| mount.path == spec.workdir) {
        return refused("the project folder is not mounted");
    }
    let relay_socket = match &spec.network {
        Network::Relay { socket, forwarder } => {
            if !socket.is_absolute() || !forwarder.program.is_absolute() {
                return refused("the relay socket and the forwarder must be absolute paths");
            }
            if socket.file_name().is_none_or(|name| name != RELAY_SOCKET_NAME) {
                return refused("the relay socket must be the job's relay.sock");
            }
            Some(socket.as_path())
        }
        _ => None,
    };
    validate_mounts(&effective_mounts(spec), relay_socket)?;
    if spec
        .signin
        .as_deref()
        .is_some_and(|volume| !is_volume_name(volume) && !is_job_volume_name(volume))
    {
        return refused("the sign-in volume is not one of ours");
    }
    for (name, value) in &spec.env {
        let valid = !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return refused("an environment name is not valid");
        }
        if RESERVED_ENV.contains(&name.as_str()) {
            return Err(VmError::Refused(format!("the job may not set {name}")));
        }
        if value.contains('\0') {
            return refused("an environment value has a zero byte");
        }
    }
    if matches!(&spec.network, Network::Named(name) if !name.starts_with("yukioshi-")) {
        return refused("the network must be one that YukiOshi created");
    }
    let limits = spec.limits;
    if !(512..=65536).contains(&limits.memory_mb)
        || !(1..=64).contains(&limits.cpus)
        || !(64..=8192).contains(&limits.pids)
    {
        return refused("the limits are outside the allowed range");
    }
    Ok(())
}

// The run line is the Linux container's: its mounts are the same paths on the host and in the
// container, and every fixture here is a POSIX path. A Windows host has no such paths, so the
// module runs on unix only. Windows paths for the container engine are not designed yet.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::mounts::Mount;

    /// The backend binary as the forwarder: the same program as the sandbox's, with its flag.
    fn test_forwarder() -> Forwarder {
        Forwarder {
            program: "/opt/yukioshi/yukioshi-agentd".into(),
            leading_args: vec!["--relay-forward".into()],
        }
    }

    fn spec() -> RunSpec {
        RunSpec {
            engine: EngineKind::Podman,
            image: "agents:1.2".into(),
            name: format!("{NAME_PREFIX}42-7-1"),
            program: "claude".into(),
            args: vec!["--print".into()],
            workdir: "/home/ana/app".into(),
            home: "/home/ana".into(),
            mounts: vec![
                Mount { path: "/home/ana/app".into(), writable: true },
                Mount { path: "/home/ana/app/.git/hooks".into(), writable: false },
                Mount { path: "/home/ana/.claude".into(), writable: true },
            ],
            env: vec![("ANTHROPIC_API_KEY".into(), "secret-value".into())],
            network: Network::None,
            limits: Limits::default(),
            user: UserMap::KeepId { uid: 1000, gid: 1000 },
            isolation: Isolation::Container,
            signin: None,
            host: Some("yukioshi.host=ab".into()),
        }
    }

    const OWN_VOLUME: &str = "yukioshi-signin-1000-claude";

    #[test]
    fn a_sign_in_volume_is_the_home_and_the_only_volume_and_the_safety_flags_stay() {
        let mut spec = spec();
        spec.signin = Some(OWN_VOLUME.into());
        let args = run_args(&spec).unwrap();
        let mount = format!(
            "--mount=type=volume,source={OWN_VOLUME},target=/yukioshi/signin,volume-nocopy"
        );
        assert!(has(&args, &mount), "the own volume is mounted");
        assert!(has(&args, "--env=HOME=/yukioshi/signin"), "HOME is the volume");
        assert_eq!(args.iter().filter(|arg| arg.starts_with("--mount=type=volume")).count(), 1);
        for flag in
            ["--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges", "--network=none"]
        {
            assert!(has(&args, flag), "missing {flag}");
        }
        assert!(!args.iter().any(|arg| arg.contains("yukioshi-signin-1000-codex")));
    }

    #[test]
    fn without_a_sign_in_volume_the_job_runs_as_before() {
        let args = run_args(&spec()).unwrap();
        assert!(has(&args, "--env=HOME=/home/ana"));
        assert!(!args.iter().any(|arg| arg.starts_with("--mount=type=volume")));
    }

    #[test]
    fn a_volume_name_that_is_not_a_sign_in_name_is_refused() {
        for name in [
            "/var/run/docker.sock",
            "yukioshi-agent-1-2-3",
            "yukioshi-signin-1000-x,ro",
            "yukioshi-signin-/",
        ] {
            let mut spec = spec();
            spec.signin = Some(name.into());
            assert!(run_args(&spec).is_err(), "{name} must be refused");
        }
    }

    #[test]
    fn a_bind_mount_cannot_be_the_sign_in_place_or_lie_in_it_or_hold_it() {
        for path in ["/yukioshi", "/yukioshi/signin", "/yukioshi/signin/x"] {
            let mut spec = spec();
            spec.signin = Some(OWN_VOLUME.into());
            spec.mounts.push(Mount { path: path.into(), writable: false });
            assert!(run_args(&spec).is_err(), "{path} must be refused");
        }
    }

    #[test]
    fn the_engine_storage_of_volumes_is_never_a_bind_mount() {
        for path in [
            "/home/ana/.local/share/containers/storage/volumes/yukioshi-signin-1000-claude/_data",
            "/home/ana/.local/share/docker/volumes/x/_data",
            "/home/ana/.local/share/containers",
        ] {
            let mut spec = spec();
            spec.mounts.push(Mount { path: path.into(), writable: false });
            assert!(run_args(&spec).is_err(), "{path} must be refused");
        }
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|arg| arg == flag)
    }

    #[test]
    fn the_run_line_has_every_safety_setting() {
        let args = run_args(&spec()).unwrap();
        for flag in [
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--network=none",
            "--init",
            "--rm",
            "--pull=never",
            "--interactive",
            "--userns=keep-id:uid=1000,gid=1000",
            "--user=1000:1000",
            "--entrypoint=claude",
            "--workdir=/home/ana/app",
            "--env=ANTHROPIC_API_KEY",
            "--label=yukioshi.managed=agent",
            "--label=yukioshi.host=ab",
        ] {
            assert!(has(&args, flag), "missing {flag}");
        }
        assert!(args.iter().any(|arg| arg.starts_with("--name=yukioshi-agent-")));
    }

    #[test]
    fn the_run_line_never_grants_privilege_or_the_engine_socket() {
        let args = run_args(&spec()).unwrap();
        let joined = args.join(" ");
        assert!(!joined.contains("--privileged"));
        assert!(!joined.contains("docker.sock"));
        assert!(!joined.contains("podman.sock"));
        assert!(!joined.contains("--cap-add"));
        assert!(!joined.contains("--pid=host"));
        assert!(!joined.contains("--network=host"));
        assert!(!joined.contains("--security-opt=seccomp=unconfined"));
    }

    #[test]
    fn secret_value_is_only_in_env_not_in_arguments() {
        let args = run_args(&spec()).unwrap();
        assert!(!args.iter().any(|arg| arg.contains("secret-value")));
    }

    #[test]
    fn project_is_mounted_at_the_same_path_and_nested_entries_come_after() {
        let args = run_args(&spec()).unwrap();
        let mounts: Vec<&String> = args.iter().filter(|arg| arg.starts_with("--mount=")).collect();
        assert_eq!(mounts[0], "--mount=type=bind,source=/home/ana/app,target=/home/ana/app");
        assert_eq!(
            mounts[1],
            "--mount=type=bind,source=/home/ana/.claude,target=/home/ana/.claude"
        );
        assert_eq!(
            mounts[2],
            "--mount=type=bind,source=/home/ana/app/.git/hooks,target=/home/ana/app/.git/hooks,readonly"
        );
    }

    #[test]
    fn read_only_project_is_mounted_read_only() {
        let mut spec = spec();
        spec.mounts[0].writable = false;
        let args = run_args(&spec).unwrap();
        assert!(args.contains(
            &"--mount=type=bind,source=/home/ana/app,target=/home/ana/app,readonly".to_owned()
        ));
    }

    #[test]
    fn user_map_depends_on_the_engine() {
        assert_eq!(
            UserMap::for_engine(EngineKind::Podman, true, 1, 2),
            UserMap::KeepId { uid: 1, gid: 2 }
        );
        assert_eq!(UserMap::for_engine(EngineKind::Docker, true, 1, 2), UserMap::RootlessRoot);
        assert_eq!(
            UserMap::for_engine(EngineKind::Docker, false, 1, 2),
            UserMap::Direct { uid: 1, gid: 2 }
        );
        let mut spec = spec();
        spec.user = UserMap::RootlessRoot;
        assert!(has(&run_args(&spec).unwrap(), "--user=0:0"));
    }

    #[test]
    fn the_relay_level_has_no_route_and_starts_the_program_through_the_forwarder() {
        let mut spec = spec();
        spec.network = Network::Relay {
            socket: "/var/tmp/job-1/relay.sock".into(),
            forwarder: test_forwarder(),
        };
        let args = run_args(&spec).unwrap();
        assert!(has(&args, "--network=none"));
        assert!(has(&args, "--entrypoint=/opt/yukioshi/yukioshi-agentd"));
        assert!(has(
            &args,
            "--mount=type=bind,source=/var/tmp/job-1/relay.sock,target=/var/tmp/job-1/relay.sock"
        ));
        assert!(has(
            &args,
            "--mount=type=bind,source=/opt/yukioshi/yukioshi-agentd,target=/opt/yukioshi/yukioshi-agentd,readonly"
        ));
        let image = args.iter().position(|arg| arg == "agents:1.2").unwrap();
        let expected = [
            "agents:1.2",
            "--relay-forward",
            "3128",
            "/var/tmp/job-1/relay.sock",
            "--",
            "claude",
            "--print",
        ];
        assert_eq!(args[image..], expected.map(String::from));
    }

    #[test]
    fn a_relay_socket_must_be_the_jobs_relay_file() {
        let mut spec = spec();
        spec.network =
            Network::Relay { socket: "/var/run/docker.sock".into(), forwarder: test_forwarder() };
        assert!(run_args(&spec).is_err());
        spec.network = Network::Relay {
            socket: "/var/tmp/job-1/docker.sock".into(),
            forwarder: test_forwarder(),
        };
        assert!(run_args(&spec).is_err());
        spec.network =
            Network::Relay { socket: "relative/relay.sock".into(), forwarder: test_forwarder() };
        assert!(run_args(&spec).is_err());
        // The forwarder program is mounted by its path, so it must be absolute too.
        spec.network = Network::Relay {
            socket: "/var/tmp/job-1/relay.sock".into(),
            forwarder: Forwarder { program: "yukioshi-agentd".into(), leading_args: Vec::new() },
        };
        assert!(run_args(&spec).is_err());
    }

    #[test]
    fn named_network_must_be_ours() {
        let mut spec = spec();
        spec.network = Network::Named("host".into());
        assert!(run_args(&spec).is_err());
        spec.network = Network::Named("yukioshi-egress".into());
        assert!(has(&run_args(&spec).unwrap(), "--network=yukioshi-egress"));
    }

    #[test]
    fn refused_settings_do_not_produce_a_line() {
        let mut bad = spec();
        bad.name = "someone-else".into();
        assert!(run_args(&bad).is_err());

        let mut bad = spec();
        bad.env.push(("PATH".into(), "/evil".into()));
        assert!(run_args(&bad).is_err());

        let mut bad = spec();
        bad.env.push(("1X".into(), "v".into()));
        assert!(run_args(&bad).is_err());

        let mut bad = spec();
        bad.mounts.push(Mount { path: "/run/user/1000/podman/podman.sock".into(), writable: true });
        assert!(run_args(&bad).is_err());

        let mut bad = spec();
        bad.limits.memory_mb = 64;
        assert!(run_args(&bad).is_err());

        let mut bad = spec();
        bad.workdir = "/elsewhere".into();
        assert!(run_args(&bad).is_err());

        let mut bad = spec();
        bad.program = "/bin/sh".into();
        assert!(run_args(&bad).is_err());
    }

    #[test]
    fn real_vm_isolation_adds_the_krun_runtime_and_nothing_else_changes() {
        let container = run_args(&spec()).unwrap();
        let mut vm = spec();
        vm.isolation = Isolation::RealVm;
        let args = run_args(&vm).unwrap();
        assert!(args.contains(&"--runtime=krun".to_owned()));
        assert!(!container.contains(&"--runtime=krun".to_owned()));
        assert_eq!(args.len(), container.len() + 1);
        assert!(Isolation::RealVm.label().contains("virtual machine"));
        assert!(!Isolation::Container.label().contains("virtual machine"));
    }

    #[test]
    fn client_env_keeps_own_values_then_the_agent_values() {
        let spec = spec();
        let env = client_env(&spec, vec![("PATH".into(), "/usr/bin".into())]);
        assert_eq!(env[0].0, "PATH");
        assert_eq!(env[1], ("ANTHROPIC_API_KEY".to_owned(), "secret-value".to_owned()));
    }
}
