#![cfg(unix)]
//! Runs whole jobs through a fake engine: a shell script that records its arguments and answers
//! the way the engine would. No container is started, so these run anywhere.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use yukioshi_agent_protocol::{Access, AgentError, AgentKind, ProcessSpec, SandboxPlan, Spawner};
use yukioshi_agent_vm::{AgentProfile, EngineKind, Limits, UserMap, VmConfig, VmSpawner};

struct Fake {
    _dir: tempfile::TempDir,
    program: PathBuf,
    log: PathBuf,
    project: PathBuf,
}

/// A fake engine. `image_exit` is the exit code of `image inspect`; `run_body` is what `start`
/// does (the program runs there, as the engine runs it after `create`).
fn fake_engine(image_exit: i32, run_body: &str) -> Fake {
    fake_engine_with(image_exit, "exit 0", run_body)
}

/// The same fake engine, with `create_body` as what `create` does. In the bodies, `PROJECT` and
/// `OTHER` stand for the project folder and a second folder of the test.
fn fake_engine_with(image_exit: i32, create_body: &str, run_body: &str) -> Fake {
    // The real path: on macOS the temporary folder is reached through a link, and a job mounts the
    // folder the link leads to.
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let log = dir.path().join("calls.log");
    let program = dir.path().join("podman");
    let project = dir.path().join("project");
    let other = dir.path().join("other");
    std::fs::create_dir(&project).unwrap();
    let create_body = create_body
        .replace("PROJECT", &project.display().to_string())
        .replace("OTHER", &other.display().to_string());
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{log}'\ncase \"$1\" in\n\
         info) echo '6.2.1|true|fedora' ;;\n\
         image) exit {image_exit} ;;\n\
         create) {create_body} ;;\n\
         start) {run_body} ;;\n\
         ps) echo 'yukioshi-agent-999999-1-1' ;;\n\
         stop|rm|network) exit 0 ;;\n\
         volume) exit 0 ;;\n\
         *) exit 2 ;;\nesac\n",
        log = log.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_startable(&program);
    // The trial starts above are not calls of the test.
    let _ = std::fs::remove_file(&log);
    Fake { _dir: dir, program, log, project }
}

/// Another test thread that starts a process at this moment gives it a copy of the handle the
/// script was written through. Until that process runs its own program, Linux refuses to start
/// the script ("text file busy").
fn wait_until_startable(program: &Path) {
    let give_up = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match std::process::Command::new(program).arg("trial").status() {
            Ok(_) => return,
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < give_up =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("the fake engine cannot be started: {error}"),
        }
    }
}

fn config(fake: &Fake, time_limit: Duration) -> VmConfig {
    VmConfig {
        engine: EngineKind::Podman,
        engine_program: fake.program.clone(),
        image: "agents:1".into(),
        backend: std::process::id(),
        // The job needs the owner of the home folder (its sign-in volume is named by it).
        home: {
            let home = fake._dir.path().join("home");
            std::fs::create_dir_all(&home).unwrap();
            home
        },
        user: UserMap::KeepId { uid: 1000, gid: 1000 },
        limits: Limits::default(),
        time_limit,
        grace: Duration::from_secs(1),
        isolation: yukioshi_agent_vm::Isolation::Container,
        forwarder: None,
        profile: Arc::new(|_kind| AgentProfile {
            program: "claude".into(),
            state: Vec::new(),
            env: vec![("CLAUDE_SETTING".into(), "secret-value".into())],
        }),
    }
}

fn spec(project: &Path) -> ProcessSpec {
    ProcessSpec {
        program: "/usr/bin/claude".into(),
        args: vec!["--print".into()],
        cwd: project.to_path_buf(),
        env_set: Default::default(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

fn plan(access: Access, network: yukioshi_agent_protocol::Network) -> SandboxPlan {
    SandboxPlan {
        outer_required: false,
        agent: AgentKind::Claude,
        access,
        network,
        isolation: Default::default(),
        endpoint: None,
        notes: None,
    }
}

fn log_text(fake: &Fake) -> String {
    std::fs::read_to_string(&fake.log).unwrap_or_default()
}

#[tokio::test]
async fn a_job_runs_in_the_container_and_reports_its_exit_code() {
    let fake = fake_engine(0, "cat; exit 3");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let mut io = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .unwrap();

    io.stdin.write_all(b"hello\n").await.unwrap();
    io.stdin.shutdown().await.unwrap();
    let mut out = String::new();
    io.stdout.read_to_string(&mut out).await.unwrap();
    assert_eq!(out, "hello\n");

    let info = io.control.wait().await;
    assert_eq!(info.code, Some(3));

    let calls = log_text(&fake);
    let run = calls.lines().find(|line| line.starts_with("create ")).expect("a run call");
    let project = fake.project.display();
    for flag in [
        "--read-only".to_owned(),
        "--cap-drop=ALL".to_owned(),
        "--network=none".to_owned(),
        "--entrypoint=claude".to_owned(),
        format!("--mount=type=bind,source={project},target={project}"),
        "--userns=keep-id:uid=1000,gid=1000".to_owned(),
    ] {
        assert!(run.contains(&flag), "missing {flag} in {run}");
    }
    assert!(!run.contains("--privileged") && !run.contains("docker.sock"));
    assert!(!calls.contains("secret-value"), "a value must not reach the command line");
    assert!(
        calls.lines().any(|line| line.starts_with("rm --force yukioshi-agent-")),
        "the container is removed after the end"
    );
}

#[tokio::test]
async fn a_read_only_plan_mounts_the_project_read_only() {
    let fake = fake_engine(0, "exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let io = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::ReadOnly, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .unwrap();
    assert_eq!(io.control.wait().await.code, Some(0));
    let project = fake.project.display();
    assert!(
        log_text(&fake)
            .contains(&format!("--mount=type=bind,source={project},target={project},readonly"))
    );
}

#[tokio::test]
async fn a_missing_image_is_reported_with_the_pull_step_and_nothing_is_pulled() {
    let fake = fake_engine(1, "exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let error = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .err()
        .unwrap();
    let text = error.to_string();
    assert!(text.contains("is not on this computer"), "{text}");
    assert!(text.contains("pull agents:1"), "{text}");
    assert!(!log_text(&fake).contains("pull"), "YukiOshi never pulls by itself");
}

#[tokio::test]
async fn a_missing_engine_is_reported_as_missing() {
    let fake = fake_engine(0, "exit 0");
    let mut config = config(&fake, Duration::from_secs(60));
    config.engine_program = fake._dir.path().join("no-such-engine");
    let spawner = VmSpawner::new(config);
    let error = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("not installed or not running"), "{error}");
}

#[tokio::test]
async fn a_job_without_a_plan_is_refused() {
    let fake = fake_engine(0, "exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let error = spawner.spawn(spec(&fake.project)).await.err().unwrap();
    assert!(matches!(error, AgentError::Unsupported(_)), "{error:?}");
}

#[tokio::test]
async fn a_job_with_network_gets_its_own_network_that_is_removed_after_the_end() {
    let fake = fake_engine(0, "exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let io = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Full),
        )
        .await
        .unwrap();
    assert_eq!(io.control.wait().await.code, Some(0));
    let calls = log_text(&fake);
    let created = calls
        .lines()
        .find(|line| line.starts_with("network create yukioshi-net-"))
        .expect("a network");
    let name = created.trim_start_matches("network create ");
    assert!(
        calls.contains(&format!(
            "--network=yukioshi-net-{}",
            name.trim_start_matches("yukioshi-net-")
        ))
    );
    assert!(
        calls.contains(&format!("network rm --force {name}")),
        "the network is removed: {calls}"
    );
}

#[tokio::test]
async fn a_real_vm_job_is_started_with_the_krun_runtime() {
    let fake = fake_engine(0, "exit 0");
    let mut config = config(&fake, Duration::from_secs(60));
    config.isolation = yukioshi_agent_vm::Isolation::RealVm;
    let spawner = VmSpawner::new(config);
    let io = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .unwrap();
    assert_eq!(io.control.wait().await.code, Some(0));
    assert!(
        log_text(&fake)
            .lines()
            .any(|line| line.starts_with("create ") && line.contains("--runtime=krun"))
    );
}

#[tokio::test]
async fn a_project_folder_that_is_missing_is_refused() {
    let fake = fake_engine(0, "exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let missing = fake.project.join("gone");
    let error = spawner
        .spawn_for(spec(&missing), &plan(Access::Project, yukioshi_agent_protocol::Network::Off))
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("is not a folder"), "{error}");
}

#[tokio::test]
async fn the_time_limit_stops_the_container_and_reports_the_end() {
    let fake = fake_engine(0, "exec sleep 30");
    let spawner = VmSpawner::new(config(&fake, Duration::from_millis(300)));
    let io = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .unwrap();
    let info = tokio::time::timeout(Duration::from_secs(20), io.control.wait())
        .await
        .expect("the job ends");
    // The fake's stop does nothing, so the watcher kills the client after the grace period.
    assert_eq!(info.signal, Some(9));
    assert!(log_text(&fake).contains("stop --time 1 yukioshi-agent-"));
}

#[tokio::test]
async fn stop_asks_the_container_to_end_and_removes_it() {
    let fake = fake_engine(0, "exec sleep 30");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(600)));
    let io = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await
        .unwrap();
    let info =
        tokio::time::timeout(Duration::from_secs(20), io.control.stop(Duration::from_secs(1)))
            .await
            .expect("stop ends the job");
    assert!(info.signal.is_some() || info.code.is_some());
    let calls = log_text(&fake);
    assert!(calls.contains("stop --time 1 yukioshi-agent-"));
    assert!(calls.lines().any(|line| line.starts_with("rm --force yukioshi-agent-")));
}

#[tokio::test]
async fn sweep_removes_the_leftovers_of_a_dead_backend() {
    let fake = fake_engine(0, "exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    assert_eq!(spawner.sweep().await.unwrap(), 1);
    let log = log_text(&fake);
    assert!(log.contains("rm --force yukioshi-agent-999999-1-1"));
    // Another computer's or WSL's backends share the engine and their process ids mean nothing
    // here, so only what carries this place's label is listed.
    let host = yukioshi_agent_vm::host_label().unwrap();
    assert!(log.contains(&format!("ps --all --filter label={host} ")), "{log}");
    assert!(log.contains(&format!("volume ls --filter=label={host} ")), "{log}");
}

#[tokio::test]
async fn a_folder_swapped_for_a_link_between_create_and_start_is_refused_and_never_started() {
    // The fake's `create` swaps the project folder for a link to another folder, as an attacker
    // with write access to the project could. The job must be refused before `start` runs.
    let swap = "mkdir -p OTHER && mv PROJECT PROJECT.old && ln -s OTHER PROJECT";
    let fake = fake_engine_with(0, swap, "echo started; exit 0");
    let spawner = VmSpawner::new(config(&fake, Duration::from_secs(60)));
    let result = spawner
        .spawn_for(
            spec(&fake.project),
            &plan(Access::Project, yukioshi_agent_protocol::Network::Off),
        )
        .await;
    let Err(error) = result else { panic!("a swapped folder must refuse the job") };
    assert!(error.to_string().contains("changed after it was checked"), "{error}");

    let calls = log_text(&fake);
    assert!(calls.lines().any(|line| line.starts_with("create ")), "the container was made");
    assert!(!calls.lines().any(|line| line.starts_with("start ")), "start never ran");
    assert!(
        calls.lines().any(|line| line.starts_with("rm --force yukioshi-agent-")),
        "the container made for the refused job is removed"
    );
}

#[tokio::test]
async fn a_project_that_holds_a_server_folder_is_refused_and_nothing_is_started() {
    use yukioshi_agent_sandbox::HiddenFolders;
    let fake = fake_engine(0, "exit 0");
    let config = config(&fake, Duration::from_secs(60));
    // The usual place, under a `.config` that is the project although the server's folder is not
    // there yet; and a folder that a client named inside a project.
    let settings = config.home.join(".config");
    std::fs::create_dir_all(&settings).unwrap();
    let spawner = VmSpawner::new(config);
    let named = HiddenFolders::default();
    named.add(&[fake.project.join("server")]).unwrap();
    spawner.hide(named);
    let off = plan(Access::Project, yukioshi_agent_protocol::Network::Off);
    for project in [&settings, &fake.project] {
        let error = spawner.spawn_for(spec(project), &off).await.err().expect("refused");
        assert!(error.to_string().contains("local server"), "{error}");
    }
    assert!(!log_text(&fake).contains("create"), "{}", log_text(&fake));
}
