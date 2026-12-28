//! A child must not inherit a descriptor that the backend holds without close-on-exec.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::AsRawFd;

use tokio::io::AsyncReadExt;
use yukioshi_agent_protocol::{ProcessSpec, Spawner};
use yukioshi_agent_sandbox::{Layout, Sandbox, Setting};
use yukioshi_agent_supervisor::Supervisor;

/// A descriptor number far from 0, 1 and 2, that the child would see if it were inherited.
const LEAKED: libc::c_int = 150;

#[tokio::test]
async fn a_child_does_not_inherit_a_descriptor_the_backend_holds() {
    let dir = tempfile::tempdir().unwrap();
    let held = File::open("/dev/null").unwrap();
    // dup2 gives the new descriptor no close-on-exec flag, so it would be inherited.
    assert!(unsafe { libc::dup2(held.as_raw_fd(), LEAKED) } == LEAKED);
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
        args: ["-c", "test -e /proc/$$/fd/150 && echo LEAK || echo CLEAN"].map(Into::into).to_vec(),
        cwd: dir.path().to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let mut io = supervisor.spawn(spec).await.expect("child starts");
    let mut out = String::new();
    io.stdout.read_to_string(&mut out).await.unwrap();
    unsafe { libc::close(LEAKED) };
    assert_eq!(out.trim(), "CLEAN", "the child inherited descriptor {LEAKED}");
}
