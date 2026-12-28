//! Terminals of jobs, with real bubblewrap runs. A job with its own pseudo-terminal gets Ctrl-C from
//! it and no other terminal. A job without one has no controlling terminal, so it cannot type into
//! the terminal of the user who started the backend.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use yukioshi_agent_protocol::Network;
use yukioshi_agent_protocol::{Access, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Homes, Jail, Layout, RelayOptions, Sandbox, Setting};

struct Folders {
    _dir: tempfile::TempDir,
    layout: Layout,
    project: PathBuf,
}

fn folders() -> Folders {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    let project = root.join("project");
    for folder in [&home, &project, &root.join("backend"), &root.join("jobs")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(project.join("main.txt"), "project").unwrap();
    let layout = Layout { home, backend: root.join("backend"), job_tools: root.join("jobs") };
    Folders { _dir: dir, layout, project }
}

fn jail(f: &Folders) -> Jail {
    Jail {
        agent: Agent::Claude,
        project: f.project.clone(),
        access: Access::Project,
        network: Network::Full,
        endpoint: None,
        relay: None,
    }
}

/// A pseudo-terminal: the master (ours) and the slave (the job's).
fn pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (-1, -1);
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    assert_eq!(rc, 0, "openpty");
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

/// Makes the descriptor `tty` the controlling terminal of a new session, as a starter does before the
/// program runs. It is set in the child, between fork and exec.
fn own_session_on(command: &mut Command, tty: i32) {
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(tty, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Reads what the pseudo-terminal shows until `until` is in it, or the time is up.
fn read_until(master: &OwnedFd, until: &str, limit: Duration) -> String {
    let mut out = Vec::new();
    let mut file = unsafe { std::fs::File::from_raw_fd(libc::dup(master.as_raw_fd())) };
    let end = Instant::now() + limit;
    let mut buf = [0u8; 4096];
    while Instant::now() < end {
        let mut poll = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut poll, 1, 100) } > 0 {
            match file.read(&mut buf) {
                Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        if String::from_utf8_lossy(&out).contains(until) {
            break;
        }
    }
    String::from_utf8_lossy(&out).replace('\r', "")
}

/// The sandbox's options with the backend's own binary, which answers the job helper mode (here the
/// test program that stands for it).
fn with_helper(layout: Layout) -> Sandbox {
    let options = RelayOptions {
        forwarder: Some(PathBuf::from(env!("CARGO_BIN_EXE_yukioshi-relay-forward"))),
        ..Default::default()
    };
    Sandbox::new(Setting::On, layout).with_homes(Homes::default()).with_relay_options(options)
}

/// The job, wrapped. The value holds the job's placeholders: it must live until the job ends.
fn wrapped(f: &Folders, script: &str, own_terminal: bool) -> yukioshi_agent_sandbox::Wrapped {
    let sandbox = with_helper(f.layout.clone());
    let spec = ProcessSpec {
        program: "/bin/sh".into(),
        args: ["-c", script].map(Into::into).to_vec(),
        cwd: f.project.clone(),
        env_set: BTreeMap::from([("HOME".to_owned(), f.layout.home.display().to_string())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let jail = jail(f);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let job = runtime.block_on(async {
        if own_terminal {
            sandbox.wrap_for_own_terminal(spec, &jail).await
        } else {
            sandbox.wrap_for(spec, &jail).await
        }
    });
    job.expect("the sandbox starts")
}

/// A job with its own terminal: it is that terminal's session, Ctrl-C from it reaches the job, and `tty`
/// names the job's own terminal.
#[test]
fn a_job_with_its_own_terminal_gets_ctrl_c_and_shows_its_own_terminal() {
    let f = folders();
    let (master, slave) = pty();
    // The job's script is plain POSIX sh: `/bin/sh` is dash on Ubuntu, which has no `((`, no `SECONDS`,
    // and ends a loop of that kind at once. The loop counts instead, so the job stays alive for Ctrl-C.
    let held = wrapped(
        &f,
        "trap 'echo GOT_INT' INT; echo ON-OWN > /dev/tty; i=0; while [ \"$i\" -lt 3000000 ]; do i=$((i+1)); done; echo END",
        true,
    );
    let job = &held;
    let mut command = Command::new(&job.program);
    command
        .args(&job.args)
        .current_dir(&job.cwd)
        .env_clear()
        .envs(&job.env_set)
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave.try_clone().unwrap()));
    own_session_on(&mut command, slave.as_raw_fd());
    let mut child = command.spawn().expect("the job starts");
    drop(slave);

    let shown = read_until(&master, "ON-OWN", Duration::from_secs(10));
    // `/dev/tty` in the job is the terminal it was given: the write shows on that terminal's master.
    // (`tty` is not used: bubblewrap's new /dev has no node for it and prints a wrong name.)
    assert!(shown.contains("ON-OWN"), "the job's /dev/tty is not its own terminal: {shown:?}");

    // Ctrl-C can only show an effect in a job that is still running: a job that has ended is reported
    // as such, so a failure below is never mistaken for a signal that did not arrive.
    let running = child.try_wait().expect("the job can be polled").is_none();
    assert!(running, "the job ended before Ctrl-C was sent: {shown:?}");

    // Ctrl-C typed into the job's terminal reaches the job.
    let mut writer = unsafe { std::fs::File::from_raw_fd(libc::dup(master.as_raw_fd())) };
    std::io::Write::write_all(&mut writer, b"\x03").unwrap();
    let after = read_until(&master, "GOT_INT", Duration::from_secs(10));
    assert!(after.contains("GOT_INT"), "Ctrl-C did not reach the job: {after:?}");
    let _ = child.kill();
    let _ = child.wait();
}

/// A job without a terminal of its own has no controlling terminal, so it cannot write to the terminal
/// of the user who started the backend (here a pseudo-terminal that is the starter's).
#[test]
fn a_job_without_a_terminal_cannot_open_the_callers_terminal() {
    let f = folders();
    let (master, caller) = pty();
    let held = wrapped(
        &f,
        "if echo INJECTED > /dev/tty 2>/dev/null; then echo OPENED; else echo REFUSED; fi",
        false,
    );
    let job = &held;
    let mut command = Command::new(&job.program);
    command
        .args(&job.args)
        .current_dir(&job.cwd)
        .env_clear()
        .envs(&job.env_set)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // The starter has the caller's terminal as its controlling terminal, as a shell would.
    let caller_fd = caller.as_raw_fd();
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(caller_fd, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().expect("the job runs");
    let answer = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    assert_eq!(answer, "REFUSED", "the job opened the caller's terminal");
    let seen = read_until(&master, "INJECTED", Duration::from_millis(800));
    assert!(!seen.contains("INJECTED"), "the caller's terminal received the job's input: {seen:?}");
}

/// A `env` that rejects GNU's `--default-signal` option, as busybox's does, put first in the job's path.
fn busybox_like_env(f: &Folders) -> PathBuf {
    let dir = f.layout.backend.parent().unwrap().join("busybox-bin");
    fs::create_dir_all(&dir).unwrap();
    let env = dir.join("env");
    fs::write(
        &env,
        "#!/bin/sh\ncase \"$1\" in\n  --default-signal=*) echo \"env: unrecognized option '$1'\" >&2; exit 125 ;;\nesac\nexec /usr/bin/env \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&env, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    dir
}

/// A job with its own terminal still starts when the `env` in its path rejects `--default-signal`: the
/// job helper sets the signal behaviour, so no `env` is run at all.
#[test]
fn a_job_with_its_own_terminal_starts_where_env_rejects_default_signal() {
    let f = folders();
    let (master, slave) = pty();
    let fake = busybox_like_env(&f);
    let sandbox = with_helper(f.layout.clone());
    let spec = ProcessSpec {
        program: "/bin/sh".into(),
        args: ["-c", "echo STARTED"].map(Into::into).to_vec(),
        cwd: f.project.clone(),
        env_set: BTreeMap::from([
            ("HOME".to_owned(), f.layout.home.display().to_string()),
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", fake.display())),
        ]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let jail = jail(&f);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let held =
        runtime.block_on(sandbox.wrap_for_own_terminal(spec, &jail)).expect("the sandbox starts");
    let job = &held;
    let mut command = Command::new(&job.program);
    command
        .args(&job.args)
        .current_dir(&job.cwd)
        .env_clear()
        .envs(&job.env_set)
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave.try_clone().unwrap()));
    own_session_on(&mut command, slave.as_raw_fd());
    let mut child = command.spawn().expect("the job starts");
    drop(slave);
    let shown = read_until(&master, "STARTED", Duration::from_secs(10));
    let _ = child.wait();
    assert!(shown.contains("STARTED"), "the job with its own terminal did not start: {shown:?}");
    assert!(!shown.contains("unrecognized"), "an env was run for the job: {shown:?}");
}

/// Without the job helper the job is refused: it is never started without its helper, and never
/// unprotected.
#[test]
fn a_job_with_its_own_terminal_is_refused_without_the_job_helper() {
    let f = folders();
    let sandbox = Sandbox::new(Setting::On, f.layout.clone()).with_homes(Homes::default());
    let spec = ProcessSpec {
        program: "/bin/sh".into(),
        args: ["-c", "echo STARTED"].map(Into::into).to_vec(),
        cwd: f.project.clone(),
        env_set: BTreeMap::from([("HOME".to_owned(), f.layout.home.display().to_string())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let jail = jail(&f);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    match runtime.block_on(sandbox.wrap_for_own_terminal(spec, &jail)) {
        Err(error) => {
            let message = error.to_string();
            assert!(
                message.contains("job helper"),
                "the refusal does not name the helper: {message}"
            );
        }
        Ok(_) => panic!("a job with its own terminal started without its job helper"),
    }
}
