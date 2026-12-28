//! What the sandbox does on Windows today, checked on a real Windows computer. Nothing here starts
//! an agent: a job with the sandbox on must be refused at every network level, and the only
//! unwrapped run is the user's own choice of sandbox "off". Only runs on Windows; a few seconds.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use yukioshi_agent_protocol::{Access, Network, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Jail, Layout, Sandbox, SandboxError, Setting};

struct Fixture {
    _dir: tempfile::TempDir,
    layout: Layout,
    project: PathBuf,
    program: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().to_path_buf();
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project folder");
    let layout = Layout {
        home: root.join("home"),
        backend: root.join("backend"),
        job_tools: root.join("jobs"),
    };
    let program = PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec is set on Windows"));
    Fixture { _dir: dir, layout, project, program }
}

fn spec(f: &Fixture) -> ProcessSpec {
    ProcessSpec {
        program: f.program.clone(),
        args: vec!["/C".into(), "exit 0".into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

fn jail(f: &Fixture, network: Network) -> Jail {
    Jail {
        agent: Agent::Other,
        project: f.project.clone(),
        access: Access::Project,
        network,
        endpoint: None,
        relay: None,
    }
}

#[tokio::test]
async fn sandbox_is_not_enforced_and_refuses_every_job() {
    let f = fixture();
    let sandbox = Sandbox::new(Setting::On, f.layout.clone());
    assert!(!sandbox.enforces(), "no Windows sandbox is wired in yet");
    for network in [Network::Off, Network::Service, Network::Full] {
        let error = sandbox
            .wrap_for(spec(&f), &jail(&f, network))
            .await
            .expect_err("a job must not start without a sandbox");
        assert!(matches!(error, SandboxError::Unavailable { .. }), "{network:?} gave {error:?}");
    }
}

#[tokio::test]
async fn service_level_is_refused_with_its_own_message() {
    let f = fixture();
    let sandbox = Sandbox::new(Setting::On, f.layout.clone());
    let error = sandbox
        .wrap_for(spec(&f), &jail(&f, Network::Service))
        .await
        .expect_err("service must be refused on Windows");
    let SandboxError::Unavailable { why, .. } = error else {
        panic!("expected Unavailable, got {error:?}");
    };
    assert!(why.contains("service"), "message does not name the level: {why}");
}

#[tokio::test]
async fn sandbox_off_runs_the_program_as_given() {
    // The user's own choice: the program is not wrapped at all, so its arguments and program
    // are unchanged. This is the only Windows path that runs an agent without a sandbox.
    let f = fixture();
    let sandbox = Sandbox::new(Setting::Off, f.layout.clone());
    let original = spec(&f);
    let wrapped = sandbox
        .wrap_for(original.clone(), &jail(&f, Network::Full))
        .await
        .expect("sandbox off wraps nothing");
    assert_eq!(wrapped.spec.program, original.program);
    assert_eq!(wrapped.spec.args, original.args);
    assert!(!sandbox.enforces());
}
