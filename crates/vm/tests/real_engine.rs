#![cfg(unix)]
//! The one real test. It runs a single short container from an image that is already on this
//! computer, while the engine is running. It never pulls, builds or starts a service, and it only
//! touches the container it made. It runs only when YUKIOSHI_VM_REAL_TEST=1 is set.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use yukioshi_agent_protocol::{Access, AgentKind, ProcessSpec, SandboxPlan, Spawner};
use yukioshi_agent_vm::{
    AgentProfile, EngineStatus, Forwarder, Limits, RELAY_SOCKET_NAME, UserMap, VmConfig, VmSpawner,
    detect, owner_ids, search_dirs,
};

const IMAGE: &str = "redis:7";

/// The first running engine that already has the image; nothing is pulled.
async fn engine_with_image() -> Option<EngineStatus> {
    let detection = detect(&search_dirs(&std::env::current_dir().unwrap())).await;
    detection.engines.into_iter().filter(|engine| engine.running).find(|engine| {
        Command::new(&engine.program)
            .args(["images", "--format", "{{.Repository}}:{{.Tag}}"])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).lines().any(|line| line == IMAGE))
            .unwrap_or(false)
    })
}

#[tokio::test]
async fn one_real_container_runs_and_leaves_nothing_behind() {
    if std::env::var_os("YUKIOSHI_VM_REAL_TEST").is_none() {
        eprintln!("skipped: set YUKIOSHI_VM_REAL_TEST=1 to run the real test");
        return;
    }
    let Some(engine) = engine_with_image().await else {
        eprintln!("skipped: no running engine has the image {IMAGE}");
        return;
    };

    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = home.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (uid, gid) = owner_ids(&project).expect("the project folder has an owner");
    let kind = engine.kind;
    let config = VmConfig {
        engine: kind,
        engine_program: engine.program.clone(),
        image: IMAGE.into(),
        backend: std::process::id(),
        home: home.clone(),
        user: UserMap::for_engine(kind, engine.rootless, uid, gid),
        limits: Limits { memory_mb: 512, cpus: 1, pids: 128 },
        time_limit: Duration::from_secs(120),
        grace: Duration::from_secs(5),
        isolation: yukioshi_agent_vm::Isolation::Container,
        profile: Arc::new(|_kind| AgentProfile {
            program: "sh".into(),
            state: Vec::new(),
            env: Vec::new(),
        }),
        forwarder: None,
    };
    let spawner = VmSpawner::new(config);
    let spec = ProcessSpec {
        program: "/usr/bin/agent".into(),
        args: vec!["-c".into(), "echo inside > marker.txt; exit 0".into()],
        cwd: project.clone(),
        env_set: Default::default(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let plan = SandboxPlan {
        outer_required: false,
        agent: AgentKind::Claude,
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Off,
        isolation: Default::default(),
        endpoint: None,
        notes: None,
    };
    let io = spawner.spawn_for(spec, &plan).await.expect("the container starts");
    let info = io.control.wait().await;
    assert_eq!(info.code, Some(0), "stderr: {}", io.control.stderr_tail());

    let marker = project.join("marker.txt");
    assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "inside");
    assert_eq!(std::fs::metadata(&marker).unwrap().uid(), uid, "the file belongs to the user");

    let left = Command::new(&engine.program)
        .args(["ps", "--all", "--filter", "label=yukioshi.managed=agent", "--format", "{{.Names}}"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&left.stdout).trim().is_empty(),
        "no container of ours is left"
    );
}

/// Stands in for the connector's relay: answers each request line that arrives on the socket.
fn fake_relay(socket: &Path) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = reader.get_mut().write_all(b"RELAY-OK\n");
        }
    });
}

/// The host's own addresses that a job must not reach: its loopback, the bridge gateway and the
/// first address of the computer (both local to this computer, no outside address is used).
fn host_addresses() -> Vec<String> {
    let mut addresses = vec!["127.0.0.1".to_owned(), "172.17.0.1".to_owned()];
    let first = Command::new("hostname").arg("-I").output().ok().and_then(|out| {
        String::from_utf8_lossy(&out.stdout).split_whitespace().next().map(str::to_owned)
    });
    addresses.extend(first);
    addresses
}

/// The `service` level, for real: the job reaches the relay socket through the forwarder and no
/// other address on this computer, not even its loopback. Only a local listener is used.
#[tokio::test]
async fn service_level_reaches_the_relay_socket_and_nothing_else() {
    if std::env::var_os("YUKIOSHI_VM_REAL_TEST").is_none() {
        eprintln!("skipped: set YUKIOSHI_VM_REAL_TEST=1 to run the real test");
        return;
    }
    let Some(engine) = engine_with_image().await else {
        eprintln!("skipped: no running engine has the image {IMAGE}");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = home.join("project");
    let endpoint = home.join("endpoint");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&endpoint).unwrap();
    let relay = endpoint.join(RELAY_SOCKET_NAME);
    fake_relay(&relay);

    // A local listener on every address of this computer: it must never be reached.
    let trap = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let trap_port = trap.local_addr().unwrap().port();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = hits.clone();
    std::thread::spawn(move || {
        for _ in trap.incoming().flatten() {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });

    let (uid, gid) = owner_ids(&project).expect("the project folder has an owner");
    let kind = engine.kind;
    // The test helper stands in for the backend binary; the flag is the one the backend passes.
    let forwarder = Forwarder {
        program: PathBuf::from(env!("CARGO_BIN_EXE_yukioshi-vm-relay-forward")),
        leading_args: vec!["--relay-forward".into()],
    };
    let config = VmConfig {
        engine: kind,
        engine_program: engine.program.clone(),
        image: IMAGE.into(),
        backend: std::process::id(),
        home: home.clone(),
        user: UserMap::for_engine(kind, engine.rootless, uid, gid),
        limits: Limits { memory_mb: 512, cpus: 1, pids: 128 },
        time_limit: Duration::from_secs(120),
        grace: Duration::from_secs(5),
        isolation: yukioshi_agent_vm::Isolation::Container,
        profile: Arc::new(|_kind| AgentProfile {
            program: "bash".into(),
            state: Vec::new(),
            env: Vec::new(),
        }),
        forwarder: Some(forwarder),
    };
    let probes: String = host_addresses()
        .iter()
        .map(|address| {
            format!(
                "if timeout 3 bash -c 'exec 3<>/dev/tcp/{address}/{trap_port}' 2>/dev/null; then echo reached {address}; fi\n"
            )
        })
        .collect();
    let script = format!(
        "exec > result.txt 2>&1\nexec 3<>/dev/tcp/127.0.0.1/3128 && printf 'CONNECT example.test:443 HTTP/1.1\\r\\n\\r\\n' >&3 \
         && read -r -t 5 line <&3 && echo \"relay $line\"\n{probes}\
         echo routes $(tail -n +2 /proc/net/route | wc -l)\n"
    );
    let spawner = VmSpawner::new(config);
    let spec = ProcessSpec {
        program: "/usr/bin/agent".into(),
        args: vec!["-c".into(), script.into()],
        cwd: project.clone(),
        env_set: Default::default(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let plan = SandboxPlan {
        outer_required: false,
        agent: AgentKind::Claude,
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Service,
        isolation: Default::default(),
        endpoint: Some(endpoint.clone()),
        notes: None,
    };
    let io = spawner.spawn_for(spec, &plan).await.expect("the container starts");
    let info = io.control.wait().await;
    assert_eq!(info.code, Some(0), "stderr: {}", io.control.stderr_tail());

    let result = std::fs::read_to_string(project.join("result.txt")).unwrap();
    assert!(result.contains("relay RELAY-OK"), "the relay socket answers: {result}");
    assert!(!result.contains("reached"), "no other address is reachable: {result}");
    assert!(result.contains("routes 0"), "the container has no route: {result}");
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the host listener was not reached"
    );

    let left = Command::new(&engine.program)
        .args(["ps", "--all", "--filter", "label=yukioshi.managed=agent", "--format", "{{.Names}}"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&left.stdout).trim().is_empty(),
        "no container of ours is left"
    );
}
