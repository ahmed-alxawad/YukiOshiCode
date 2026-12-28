//! Real Seatbelt runs with harmless programs of our own, through `sandbox-exec`. Only runs on a Mac.
//! Secrets are fake and live in a temporary home folder, which is the home the profile is built from.
#![cfg(target_os = "macos")]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use yukioshi_agent_protocol::Network;
use yukioshi_agent_protocol::{Access, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Homes, Jail, Layout, Sandbox, Setting};

struct Folders {
    _dir: tempfile::TempDir,
    layout: Layout,
    project: PathBuf,
}

fn folders() -> Folders {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let project = home.join("Projects/p");
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(root.join("backend")).unwrap();
    fs::create_dir_all(root.join("jobs")).unwrap();
    fs::write(home.join(".ssh/id_ed25519"), "FAKE-SSH-KEY").unwrap();
    fs::write(project.join("main.txt"), "project").unwrap();
    let layout = Layout { home, backend: root.join("backend"), job_tools: root.join("jobs") };
    Folders { _dir: dir, layout, project }
}

/// Runs a shell script as a job, under the Seatbelt profile the sandbox writes for it.
fn run(f: &Folders, script: &str) -> std::process::Output {
    let sandbox = Sandbox::new(Setting::On, f.layout.clone()).with_homes(Homes::default());
    let spec = ProcessSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::from([("HOME".to_owned(), f.layout.home.display().to_string())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let jail = Jail {
        agent: Agent::Claude,
        project: f.project.clone(),
        access: Access::Project,
        network: Network::Off,
        endpoint: None,
        relay: None,
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let wrapped = runtime.block_on(sandbox.wrap_for(spec, &jail)).expect("the sandbox starts");
    let mut command = Command::new(&wrapped.spec.program);
    command
        .args(&wrapped.spec.args)
        .current_dir(&wrapped.spec.cwd)
        .env_clear()
        .envs(&wrapped.spec.env_set);
    command.output().expect("the job runs")
}

/// The project is read, and its parent folders keep their metadata so that its path resolves.
#[test]
fn the_project_is_read_and_its_parents_resolve() {
    let f = folders();
    let out = run(
        &f,
        "cat \"$PWD/main.txt\" && test -d \"$PWD\" && test -d \"$HOME/Projects\" && echo RESOLVED",
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("project"), "the project cannot be read: {text:?}");
    assert!(text.contains("RESOLVED"), "the parent folders do not resolve: {text:?}");
}

/// Secrets under the home folder are not read, and the home folder cannot be listed.
#[test]
fn a_secret_under_home_is_not_read_and_home_cannot_be_listed() {
    let f = folders();
    let out = run(
        &f,
        "cat \"$HOME/.ssh/id_ed25519\" 2>/dev/null && echo SECRET-READ; \
         ls \"$HOME\" >/dev/null 2>&1 && echo HOME-LISTED; echo CHECKED",
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(!text.contains("FAKE-SSH-KEY"), "the secret was read: {text:?}");
    assert!(!text.contains("SECRET-READ"), "the secret was read: {text:?}");
    assert!(!text.contains("HOME-LISTED"), "the home folder was listed: {text:?}");
    assert!(text.contains("CHECKED"), "the script did not finish: {text:?}");
}
