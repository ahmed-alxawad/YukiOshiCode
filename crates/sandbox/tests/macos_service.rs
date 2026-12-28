//! The `service` network level on macOS, checked on a real Mac: it is refused when no relay
//! forwarder is set (never widened), and the Seatbelt tool is found with the sandbox on. Does not
//! start any program. Only runs on a Mac; a few seconds.
#![cfg(target_os = "macos")]

use std::collections::BTreeMap;
use std::path::PathBuf;

use yukioshi_agent_protocol::{Access, Network, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Homes, Jail, Layout, Sandbox, SandboxError, Setting};

fn fixture() -> (tempfile::TempDir, Layout, PathBuf) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().to_path_buf();
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project folder");
    let layout = Layout {
        home: root.join("home"),
        backend: root.join("backend"),
        job_tools: root.join("jobs"),
    };
    (dir, layout, project)
}

#[tokio::test]
async fn service_without_a_relay_forwarder_is_refused() {
    let (_dir, layout, project) = fixture();
    let sandbox = Sandbox::new(Setting::On, layout).with_homes(Homes::default());
    let spec = ProcessSpec {
        program: PathBuf::from("/bin/echo"),
        args: vec!["hello".into()],
        cwd: project.clone(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let jail = Jail {
        agent: Agent::Other,
        project,
        access: Access::Project,
        network: Network::Service,
        endpoint: None,
        relay: None,
    };
    let error =
        sandbox.wrap_for(spec, &jail).await.expect_err("service with no forwarder must not start");
    let SandboxError::Unavailable { why, .. } = error else {
        panic!("expected Unavailable, got {error:?}");
    };
    assert!(why.contains("relay forwarder"), "unexpected reason: {why}");
}

#[test]
fn sandbox_tool_is_found_with_the_setting_on() {
    let (_dir, layout, _project) = fixture();
    assert!(Sandbox::new(Setting::On, layout.clone()).with_homes(Homes::default()).enforces());
    assert!(!Sandbox::new(Setting::Off, layout).with_homes(Homes::default()).enforces());
}
