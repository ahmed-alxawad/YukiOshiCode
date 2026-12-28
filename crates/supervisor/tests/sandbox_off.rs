//! With the sandbox off, the backend still cleans the environment of a child: provider keys and the
//! socket variables of the user's session do not reach it. The descriptor rule is in `descriptors.rs`.
#![cfg(unix)]

use std::collections::BTreeMap;

use tokio::io::AsyncReadExt;
use yukioshi_agent_protocol::{ProcessSpec, Spawner};
use yukioshi_agent_sandbox::{Layout, Sandbox, Setting};
use yukioshi_agent_supervisor::Supervisor;

#[tokio::test]
async fn with_the_sandbox_off_a_child_still_gets_no_secret_or_socket_variable() {
    let dir = tempfile::tempdir().unwrap();
    // Set for this test binary only: this file holds one test, so no other test reads them at once.
    unsafe {
        std::env::set_var("ANTHROPIC_API_KEY", "FAKE-KEY");
        std::env::set_var("SSH_AUTH_SOCK", "/run/fake-agent.sock");
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/fake-bus");
        std::env::set_var("XDG_RUNTIME_DIR", "/run/user/fake");
    }
    let layout = Layout {
        home: dir.path().join("home"),
        backend: dir.path().join("backend"),
        job_tools: dir.path().join("jobs"),
    };
    let supervisor =
        Supervisor::start(dir.path().join("state"), Sandbox::new(Setting::Off, layout))
            .expect("supervisor starts");
    let spec = ProcessSpec {
        program: "/bin/sh".into(),
        args: [
            "-c",
            "echo \"${ANTHROPIC_API_KEY:-none} ${SSH_AUTH_SOCK:-none} ${DBUS_SESSION_BUS_ADDRESS:-none} ${XDG_RUNTIME_DIR:-none} ${PATH:+path}\"",
        ]
        .map(Into::into)
        .to_vec(),
        cwd: dir.path().to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let mut io = supervisor.spawn(spec).await.expect("child starts");
    let mut out = String::new();
    io.stdout.read_to_string(&mut out).await.unwrap();
    assert_eq!(out.trim(), "none none none none path", "the child got a variable it must not have");
}
