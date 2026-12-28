#![cfg(unix)]
//! The sign-in volume rules, through whole jobs and a fake engine. The fake answers `volume ls`,
//! `volume inspect` and `ps --filter volume=` from files the test writes, and records every call.
//! No container is started, so these run anywhere.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{Access, AgentKind, ProcessSpec, SandboxPlan, Spawner};
use yukioshi_agent_vm::{
    AgentProfile, EngineKind, Limits, UserMap, VmConfig, VmSpawner, owner_ids,
};

struct Fake {
    dir: tempfile::TempDir,
    program: PathBuf,
    project: PathBuf,
    home: PathBuf,
    uid: u32,
}

impl Fake {
    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("calls.log")).unwrap_or_default()
    }

    fn set(&self, file: &str, text: &str) {
        std::fs::write(self.dir.path().join(file), text).unwrap();
    }

    /// Makes a volume the engine "has": its name in the listing and its inspection.
    fn volume(&self, name: &str, json: Value) {
        let names = self.dir.path().join("names.txt");
        let mut listed = std::fs::read_to_string(&names).unwrap_or_default();
        listed.push_str(&format!("{name}\n"));
        std::fs::write(names, listed).unwrap();
        self.set(&format!("vol-{name}.json"), &json.to_string());
    }
}

/// A fake engine. `run_body` is what `start` does, as the engine runs the program after `create`.
fn fake(run_body: &str) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let home = dir.path().join("home");
    std::fs::create_dir(&project).unwrap();
    std::fs::create_dir(&home).unwrap();
    let uid = owner_ids(&home).unwrap().0;
    let base = dir.path().display().to_string();
    let program = dir.path().join("podman");
    let script = format!(
        "#!/bin/sh\n\
         D='{base}'\n\
         echo \"$@\" >> \"$D/calls.log\"\n\
         case \"$1\" in\n\
         info) echo '6.2.1|true|fedora' ;;\n\
         image) exit 0 ;;\n\
         volume) case \"$2\" in\n\
           ls) cat \"$D/names.txt\" 2>/dev/null || true ;;\n\
           inspect) cat \"$D/vol-$4.json\" 2>/dev/null || exit 1 ;;\n\
           *) exit 0 ;;\n\
           esac ;;\n\
         create) exit 0 ;;\n\
         run) case \"$*\" in *source=yukioshi-home-*target=/from*) [ -f \"$D/copyfail\" ] && exit 1 ;; esac; exit 0 ;;\n\
         start) {run_body} ;;\n\
         ps) case \"$*\" in *volume=*) cat \"$D/users.txt\" 2>/dev/null || true ;; *) echo 'yukioshi-agent-999999-1-1' ;; esac ;;\n\
         stop|rm|network) exit 0 ;;\n\
         *) exit 2 ;;\n\
         esac\n"
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    Fake { dir, program, project, home, uid }
}

fn config(fake: &Fake) -> VmConfig {
    VmConfig {
        engine: EngineKind::Podman,
        engine_program: fake.program.clone(),
        image: "agents:1".into(),
        backend: std::process::id(),
        home: fake.home.clone(),
        user: UserMap::KeepId { uid: fake.uid, gid: fake.uid },
        limits: Limits::default(),
        time_limit: Duration::from_secs(60),
        grace: Duration::from_secs(1),
        isolation: yukioshi_agent_vm::Isolation::Container,
        forwarder: None,
        profile: Arc::new(|kind| AgentProfile {
            program: match kind {
                AgentKind::Codex => "codex".into(),
                _ => "claude".into(),
            },
            state: Vec::new(),
            env: Vec::new(),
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

/// The valid volume of one user's agent, as the engine would inspect it.
fn good(name: &str, uid: u32, agent: &str) -> Value {
    json!({
        "Name": name,
        "Driver": "local",
        "Options": null,
        "Labels": {
            "yukioshi.managed": "signin",
            "yukioshi.agent": agent,
            "yukioshi.owner": uid.to_string()
        }
    })
}

#[tokio::test]
async fn a_job_gets_a_new_home_volume_seeded_from_its_own_sign_in_and_never_the_sign_in_itself() {
    let fake = fake("exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    fake.volume(&claude, good(&claude, fake.uid, "claude"));
    let spawner = VmSpawner::new(config(&fake));
    let io = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await;
    assert!(io.is_ok(), "the job starts");
    let log = fake.log();
    // The job's HOME is a volume of its own, never the sign-in volume.
    assert!(log.contains("--mount=type=volume,source=yukioshi-home-"), "a job HOME volume: {log}");
    assert!(log.contains("target=/yukioshi/signin,volume-nocopy"));
    assert!(log.contains("--env=HOME=/yukioshi/signin"));
    assert!(!log.contains(&format!("source={claude},target=/yukioshi/signin")), "not the sign-in");
    // The copy into the job's HOME reads the sign-in read-only, and only the allowlisted file.
    assert!(
        log.contains(&format!("source={claude},target=/from,readonly")),
        "seeded from it: {log}"
    );
    assert!(log.contains(".claude/.credentials.json"), "only the allowlisted file is copied");
    assert!(!log.contains("volume prune"), "nothing is pruned");
}

#[tokio::test]
async fn an_agent_sees_only_its_own_volume() {
    let fake = fake("exit 0");
    let codex = format!("yukioshi-signin-{}-codex", fake.uid);
    fake.volume(&codex, good(&codex, fake.uid, "codex"));
    let spawner = VmSpawner::new(config(&fake));
    let _io = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await.unwrap();
    let log = fake.log();
    assert!(!log.contains("volume-nocopy"), "the claude job has no volume: codex's is not its own");
    assert!(!log.contains(&codex));
    assert!(log.contains("--env=HOME=") && !log.contains("--env=HOME=/yukioshi/signin"));
}

#[tokio::test]
async fn a_volume_with_driver_options_is_refused_and_no_container_is_made() {
    let fake = fake("exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    let mut bound = good(&claude, fake.uid, "claude");
    bound["Options"] = json!({"type": "none", "o": "bind", "device": "/home/ana"});
    fake.volume(&claude, bound);
    let spawner = VmSpawner::new(config(&fake));
    let refused = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await;
    assert!(refused.is_err(), "driver options are refused");
    assert!(!fake.log().contains("create "), "nothing is created");
    assert!(!fake.log().contains("start "), "nothing is started");
}

#[tokio::test]
async fn a_volume_with_a_wrong_label_is_refused() {
    let fake = fake("exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    let mut wrong = good(&claude, fake.uid, "claude");
    wrong["Labels"]["yukioshi.agent"] = json!("codex");
    fake.volume(&claude, wrong);
    let spawner = VmSpawner::new(config(&fake));
    assert!(spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await.is_err());
    assert!(!fake.log().contains("create "));
}

#[tokio::test]
async fn a_volume_that_a_container_uses_refuses_the_job() {
    let fake = fake("exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    fake.volume(&claude, good(&claude, fake.uid, "claude"));
    fake.set("users.txt", "yukioshi-agent-1-1-1\n");
    let spawner = VmSpawner::new(config(&fake));
    let refused = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await;
    assert!(refused.is_err(), "a running user of the volume refuses the job");
    assert!(!fake.log().contains("create "));
}

#[tokio::test]
async fn a_second_job_of_one_agent_is_refused_until_the_first_has_ended() {
    let fake = fake("sleep 1; exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    fake.volume(&claude, good(&claude, fake.uid, "claude"));
    let spawner = VmSpawner::new(config(&fake));
    let first = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await.unwrap();
    let second = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await;
    let message = second.err().expect("the second job is refused").to_string();
    assert!(message.contains("claude"), "the message names the agent: {message}");
    let _ = first.control.wait().await;
    let third = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await;
    assert!(third.is_ok(), "once the first job has ended, a job of the agent starts");
}

#[tokio::test]
async fn without_a_sign_in_volume_two_jobs_of_one_agent_run_together() {
    let fake = fake("sleep 1; exit 0");
    let spawner = VmSpawner::new(config(&fake));
    let _first = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await.unwrap();
    let second = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await;
    assert!(second.is_ok(), "no volume is shared, so nothing is refused");
}

#[tokio::test]
async fn a_job_of_another_agent_runs_next_to_a_running_job() {
    let fake = fake("sleep 1; exit 0");
    let spawner = VmSpawner::new(config(&fake));
    let _claude = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await.unwrap();
    let codex = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Codex)).await;
    assert!(codex.is_ok(), "one job per agent, not one job in all");
}

/// Waits until the engine was asked for `wanted`, or fails.
async fn called(fake: &Fake, wanted: &str) {
    for _ in 0..200 {
        if fake.log().contains(wanted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never called with {wanted}: {}", fake.log());
}

#[tokio::test]
async fn a_home_volume_is_kept_when_the_sign_in_cannot_be_copied_back() {
    let fake = fake("exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    fake.volume(&claude, good(&claude, fake.uid, "claude"));
    fake.set("copyfail", "");
    let spawner = VmSpawner::new(config(&fake));
    let _io = spawner.spawn_for(spec(&fake.project), &plan(AgentKind::Claude)).await.unwrap();
    called(&fake, "source=yukioshi-home-").await;
    called(&fake, "target=/from").await;
    // Time for the removal that must not happen.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!fake.log().contains("volume rm"), "the only good sign-in stays: {}", fake.log());
}

#[tokio::test]
async fn the_sweep_stores_the_sign_in_of_a_dead_backends_job_before_it_removes_its_home() {
    let fake = fake("exit 0");
    let claude = format!("yukioshi-signin-{}-claude", fake.uid);
    fake.volume(&claude, good(&claude, fake.uid, "claude"));
    // No process has this id, so the volume belongs to a backend that is gone.
    let left = "yukioshi-home-999999999-1-1";
    fake.volume(left, json!({"Name": left, "Labels": {"yukioshi.agent": "claude"}}));
    fake.set("copyfail", "");
    let spawner = VmSpawner::new(config(&fake));
    spawner.sweep().await.unwrap();
    assert!(!fake.log().contains("volume rm"), "kept while the copy fails: {}", fake.log());

    std::fs::remove_file(fake.dir.path().join("copyfail")).unwrap();
    spawner.sweep().await.unwrap();
    let log = fake.log();
    let copy = log.rfind(&format!("source={left},target=/from")).expect("copied back");
    let removal = log.find(&format!("volume rm {left}")).expect("removed");
    assert!(copy < removal && log.contains("--env=NEWER_ONLY=1"), "{log}");
}
