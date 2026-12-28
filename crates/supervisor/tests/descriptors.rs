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

/// Prints LEAK when descriptor 150 is open in the shell. /dev/fd exists on Linux and macOS; /proc does not on macOS.
const PROBE: &str = "test -e /dev/fd/150 && echo LEAK || echo CLEAN";

#[tokio::test]
async fn a_child_does_not_inherit_a_descriptor_the_backend_holds() {
    let dir = tempfile::tempdir().unwrap();
    let held = File::open("/dev/null").unwrap();
    // dup2 gives the new descriptor no close-on-exec flag, so it would be inherited.
    assert!(unsafe { libc::dup2(held.as_raw_fd(), LEAKED) } == LEAKED);
    // Positive control: a plain child that inherits the held descriptor must make the probe say LEAK,
    // otherwise the CLEAN result below could mean the probe cannot see descriptors at all.
    let control = std::process::Command::new("/bin/sh").args(["-c", PROBE]).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&control.stdout).trim(),
        "LEAK",
        "the probe cannot see an inherited descriptor"
    );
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
        args: ["-c", PROBE].map(Into::into).to_vec(),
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
