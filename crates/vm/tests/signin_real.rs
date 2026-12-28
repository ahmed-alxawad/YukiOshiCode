#![cfg(unix)]
//! The job HOME and the sign-in volume with a real Docker engine (rootful here) and the image
//! `redis:7`, which must already be on this computer (nothing is pulled or built). The program in
//! the job is `sh`, a fake agent. Only volumes with a test tag, or the test's own backend id, are
//! made, and each one is removed by its exact name when the test ends. Runs only when
//! YUKIOSHI_VM_REAL_TEST=1 is set.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use yukioshi_agent_protocol::{Access, AgentKind, ProcessSpec, SandboxPlan, Spawner};
use yukioshi_agent_vm::signin;
use yukioshi_agent_vm::{
    AgentProfile, EngineKind, Limits, UserMap, VmConfig, VmSpawner, find_in, owner_ids, search_dirs,
};

const IMAGE: &str = "redis:7";

fn docker() -> Option<PathBuf> {
    if std::env::var_os("YUKIOSHI_VM_REAL_TEST").is_none() {
        eprintln!("skipped: set YUKIOSHI_VM_REAL_TEST=1 to run the real test");
        return None;
    }
    find_in(&search_dirs(&std::env::current_dir().unwrap()), "docker")
}

fn config(engine: &Path, home: &Path, uid: u32, gid: u32) -> VmConfig {
    VmConfig {
        engine: EngineKind::Docker,
        engine_program: engine.to_path_buf(),
        image: IMAGE.into(),
        backend: std::process::id(),
        home: home.to_path_buf(),
        user: UserMap::Direct { uid, gid },
        limits: Limits::default(),
        time_limit: Duration::from_secs(120),
        grace: Duration::from_secs(1),
        isolation: yukioshi_agent_vm::Isolation::Container,
        forwarder: None,
        profile: Arc::new(|_kind| AgentProfile {
            program: "sh".into(),
            state: Vec::new(),
            env: Vec::new(),
        }),
    }
}

fn spec(project: &Path, script: &str) -> ProcessSpec {
    ProcessSpec {
        program: "/usr/bin/claude".into(),
        args: vec!["-c".into(), script.into()],
        cwd: project.to_path_buf(),
        env_set: Default::default(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

fn plan(agent: AgentKind) -> SandboxPlan {
    SandboxPlan {
        outer_required: false,
        agent,
        access: Access::Project,
        network: yukioshi_agent_protocol::Network::Off,
        isolation: Default::default(),
        endpoint: None,
        notes: None,
    }
}

/// Runs one job to its end and returns what it printed.
async fn run(spawner: &VmSpawner, project: &Path, agent: AgentKind, script: &str) -> String {
    let mut io = spawner
        .spawn_for(spec(project, script), &plan(agent))
        .await
        .unwrap_or_else(|error| panic!("the job starts: {error}"));
    io.stdin.shutdown().await.unwrap();
    let mut out = String::new();
    io.stdout.read_to_string(&mut out).await.unwrap();
    let _ = io.control.wait().await;
    out
}

/// Runs a short command as the user in a container that has only one volume, at `/s`. Test-only:
/// it plants content in a volume the way an old sign-in could have left it.
fn plant(engine: &Path, volume: &str, uid: u32, gid: u32, script: &str) {
    let status = Command::new(engine)
        .args([
            "run",
            "--rm",
            "--pull=never",
            "--network=none",
            "--entrypoint=sh",
            &format!("--user={uid}:{gid}"),
            &format!("--mount=type=volume,source={volume},target=/s,volume-nocopy"),
            IMAGE,
            "-c",
            script,
        ])
        .status()
        .unwrap();
    assert!(status.success(), "the test plants its content");
}

/// The job HOME volumes of this test's backend that are left.
fn home_volumes_left(engine: &Path, backend: u32) -> Vec<String> {
    let prefix = format!("yukioshi-home-{backend}-");
    let text = Command::new(engine)
        .args(["volume", "ls", "--format", "{{.Name}}"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    text.lines().filter(|name| name.starts_with(&prefix)).map(str::to_owned).collect()
}

/// Removes the test's volumes by their exact names when the test ends, also when it fails.
struct Cleanup {
    engine: PathBuf,
    names: Vec<String>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for name in &self.names {
            let _ = Command::new(&self.engine).args(["volume", "rm", name]).status();
        }
    }
}

fn volume_listed(engine: &Path, name: &str) -> bool {
    Command::new(engine)
        .args(["volume", "ls", "--format", "{{.Name}}"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).lines().any(|line| line == name))
        .unwrap_or(false)
}

/// The sign-in volume of an agent keeps only the allowlisted files; hooks, settings and other
/// files of a job never reach a later job, a refreshed sign-in does, and planted links and extra
/// files in the sign-in volume are not followed or passed on.
#[tokio::test]
async fn real_jobs_get_a_fresh_home_with_only_the_allowlisted_sign_in() {
    let Some(engine) = docker() else { return };
    let backend = std::process::id();
    let scratch = tempfile::tempdir().unwrap();
    let project = std::fs::canonicalize(scratch.path()).unwrap().join("project");
    std::fs::create_dir(&project).unwrap();
    let home = std::fs::canonicalize(scratch.path()).unwrap().join("home");
    std::fs::create_dir(&home).unwrap();
    let (uid, gid) = owner_ids(&home).unwrap();
    let user = UserMap::Direct { uid, gid };

    let claude = signin::volume_name(uid, "claude", Some(&format!("t{backend}")));
    let spawner =
        VmSpawner::new(config(&engine, &home, uid, gid)).for_signin_test(&format!("t{backend}"));
    let _cleanup = Cleanup { engine: engine.clone(), names: vec![claude.clone()] };
    signin::create(&engine, IMAGE, &claude, uid, "claude", user).await.unwrap();

    // 1. A job plants a hook, settings, a shell start file and a config, and a credential.
    let first = run(
        &spawner,
        &project,
        AgentKind::Claude,
        "mkdir -p \"$HOME/.claude/hooks\" && echo token-1 > \"$HOME/.claude/.credentials.json\" && \
         echo '{}' > \"$HOME/.claude/settings.json\" && echo 'echo planted' > \"$HOME/.claude/hooks/h.sh\" && \
         echo x > \"$HOME/.bashrc\" && echo '{}' > \"$HOME/.claude.json\"; echo done",
    )
    .await;
    assert!(first.contains("done"), "the first job ran: {first}");

    // 2. The next job has the credential, and none of the planted files.
    let probe = "cat \"$HOME/.claude/.credentials.json\"; echo; for f in .claude/settings.json \
                 .claude/hooks .bashrc .claude.json; do test -e \"$HOME/$f\" && echo PRESENT $f; done; echo end";
    let second = run(&spawner, &project, AgentKind::Claude, probe).await;
    assert!(second.contains("token-1"), "the allowlisted sign-in reaches the next job: {second}");
    assert!(!second.contains("PRESENT"), "no hook, settings or config reaches a job: {second}");

    // 3. A refreshed sign-in is stored and reaches the job after it.
    run(
        &spawner,
        &project,
        AgentKind::Claude,
        "echo token-2 > \"$HOME/.claude/.credentials.json\"",
    )
    .await;
    let third =
        run(&spawner, &project, AgentKind::Claude, "cat \"$HOME/.claude/.credentials.json\"").await;
    assert!(third.contains("token-2"), "the refreshed sign-in persists: {third}");

    // 4. A job that puts a link at the sign-in file: it is not stored, and the old one is kept.
    run(
        &spawner,
        &project,
        AgentKind::Claude,
        "rm -f \"$HOME/.claude/.credentials.json\"; ln -s /etc/passwd \"$HOME/.claude/.credentials.json\"",
    )
    .await;
    let fourth =
        run(&spawner, &project, AgentKind::Claude, "cat \"$HOME/.claude/.credentials.json\"").await;
    assert!(
        fourth.contains("token-2") && !fourth.contains("root:"),
        "the link is not stored: {fourth}"
    );

    // 5. A link planted in the sign-in volume itself is not followed when the job is filled.
    plant(
        &engine,
        &claude,
        uid,
        gid,
        "rm -f /s/.claude/.credentials.json; ln -s /etc/passwd /s/.claude/.credentials.json",
    );
    let fifth = run(&spawner, &project, AgentKind::Claude, probe).await;
    assert!(
        !fifth.contains("root:") && !fifth.contains("token-2"),
        "a planted link is not followed: {fifth}"
    );

    // 6. Extra files planted in an old sign-in volume do not reach a job; a credential does.
    plant(
        &engine,
        &claude,
        uid,
        gid,
        "rm -f /s/.claude/.credentials.json; echo token-3 > /s/.claude/.credentials.json; \
         echo x > /s/.bashrc; mkdir -p /s/.claude/hooks; echo x > /s/.claude/hooks/h.sh; \
         echo '{}' > /s/.claude/settings.json; echo '{}' > /s/.claude.json",
    );
    let sixth = run(&spawner, &project, AgentKind::Claude, probe).await;
    assert!(sixth.contains("token-3"), "the credential of the volume is used: {sixth}");
    assert!(!sixth.contains("PRESENT"), "extra files of an old volume do not reach a job: {sixth}");

    // Nothing of this test's job HOMEs is left: each one is removed when its job has ended.
    assert!(home_volumes_left(&engine, backend).is_empty(), "no job HOME volume is left");

    // A dead backend's job HOME volume is swept at the next start.
    let dead = 3_999_999u32;
    let made = Command::new(&engine)
        .args([
            "volume",
            "create",
            "--driver=local",
            "--label=yukioshi.managed=job-home",
            "--label=yukioshi.agent=claude",
            &format!("--label=yukioshi.backend={dead}"),
            &format!("--label={}", yukioshi_agent_vm::host_label().unwrap()),
            &format!("yukioshi-home-{dead}-1-1"),
        ])
        .status()
        .unwrap();
    assert!(made.success());
    let _dead_cleanup =
        Cleanup { engine: engine.clone(), names: vec![format!("yukioshi-home-{dead}-1-1")] };
    spawner.sweep().await.unwrap();
    assert!(!volume_listed(&engine, &format!("yukioshi-home-{dead}-1-1")), "swept");

    assert!(signin::remove(&engine, &claude, uid, "claude").await.unwrap());
    assert!(!volume_listed(&engine, &claude), "the test's sign-in volume is removed");
}
