//! Real processes, started through the supervisor. The same tests run on every system: each
//! child is this test binary again, running the helper test below with a role in its environment.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command as StdCommand, Stdio};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use yukioshi_agent_protocol::{AGENT_MARK_ENV, ChildIo, ProcessId, ProcessSpec, Spawner};
use yukioshi_agent_sandbox::{Layout, Sandbox, Setting};
use yukioshi_agent_supervisor::Supervisor;

const ROLE: &str = "YUKIOSHI_MEMBERSHIP_ROLE";
const MARKER: &str = "YUKIOSHI_PID ";
const LONG: Duration = Duration::from_secs(60);

/// Runs in a child started by these tests, and does nothing in a normal test run.
#[test]
fn membership_helper() {
    let Ok(role) = std::env::var(ROLE) else { return };
    match role.as_str() {
        "parent" => {
            spawn_self("grandchild");
            std::thread::sleep(LONG);
        }
        "leader" => {
            spawn_self("middle");
            std::thread::sleep(LONG);
        }
        "middle" => {
            // Starts its child, then ends: the child is left with no parent.
            spawn_self("grandchild");
        }
        "grandchild" => {
            println!("{MARKER}{}", std::process::id());
            std::thread::sleep(LONG);
        }
        _ => panic!("unknown role {role}"),
    }
}

/// Starts this test binary as the helper with `role`, and does not wait for it. The mark is
/// removed, so that only the membership check can find the process. The output is inherited, so
/// that a grandchild reports its process id through the same pipe. The helper is left to run on
/// purpose: a grandchild that outlives its parent is the case under test.
#[allow(clippy::zombie_processes)]
fn spawn_self(role: &str) {
    StdCommand::new(std::env::current_exe().expect("test binary path"))
        .args(["--exact", "membership_helper", "--nocapture", "--test-threads=1"])
        .env(ROLE, role)
        .env_remove(AGENT_MARK_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
        .expect("helper starts");
}

fn spec(role: &str) -> ProcessSpec {
    ProcessSpec {
        program: std::env::current_exe().expect("test binary path"),
        args: ["--exact", "membership_helper", "--nocapture", "--test-threads=1"]
            .map(Into::into)
            .to_vec(),
        // The test binary's own folder: a project that held the test home folder would be refused.
        cwd: std::env::current_exe()
            .expect("test binary path")
            .parent()
            .expect("a folder")
            .to_path_buf(),
        env_set: BTreeMap::from([(ROLE.to_owned(), role.to_owned())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

/// The process id and start time of a live process, read the same way the backend reads them.
fn identity(pid: u32) -> ProcessId {
    ProcessId { pid, started: started(pid) }
}

#[cfg(target_os = "linux")]
fn started(pid: u32) -> u64 {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat is readable");
    let after_name = text.rsplit_once(')').expect("stat has a name").1;
    after_name.split_whitespace().nth(19).and_then(|field| field.parse().ok()).expect("start time")
}

#[cfg(target_os = "macos")]
fn started(pid: u32) -> u64 {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let got = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    assert_eq!(got, size, "the process is readable");
    info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec
}

#[cfg(windows)]
fn started(pid: u32) -> u64 {
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    assert!(!raw.is_null(), "the process is readable");
    let handle = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe {
        use std::os::windows::io::AsRawHandle;
        GetProcessTimes(
            handle.as_raw_handle() as _,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    assert!(ok != 0, "the times are readable");
    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
}

/// Reads lines from the child's output until one carries the marker, and returns its process id.
async fn grandchild_pid(stdout: Box<dyn tokio::io::AsyncRead + Send + Unpin>) -> u32 {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        let line = lines.next_line().await.expect("output is readable").expect("a marker line");
        if let Some(found) = line.find(MARKER) {
            let digits = &line[found + MARKER.len()..];
            return digits.trim().parse().expect("a process id");
        }
    }
}

fn state_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("yukioshi-membership-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("state folder");
    dir
}

async fn start(name: &str, role: &str) -> (Supervisor, ChildIo) {
    start_with(name, role, Setting::On).await
}

/// On Windows the sandbox starts jobs through its launcher, `yukioshi-sandbox-windows.exe`, which is a
/// binary of the sandbox crate: cargo does not build it for this crate's tests. The backend workflow
/// builds it and names it in `YUKIOSHI_SANDBOX_WINDOWS_LAUNCHER`; without the launcher the sandbox
/// refuses every job, so a missing launcher is a failure, not a skip.
#[cfg(windows)]
fn with_launcher(sandbox: yukioshi_agent_sandbox::Sandbox) -> yukioshi_agent_sandbox::Sandbox {
    let launcher = std::env::var_os("YUKIOSHI_SANDBOX_WINDOWS_LAUNCHER")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            exe.ancestors()
                .skip(1)
                .take(4)
                .map(|folder| folder.join("yukioshi-sandbox-windows.exe"))
                .find(|candidate| candidate.is_file())
        })
        .expect("yukioshi-sandbox-windows.exe is not built: build -p yukioshi-agent-sandbox --bin yukioshi-sandbox-windows and set YUKIOSHI_SANDBOX_WINDOWS_LAUNCHER");
    sandbox.with_windows(yukioshi_agent_sandbox::WindowsOptions { launcher })
}

#[cfg(not(windows))]
fn with_launcher(sandbox: yukioshi_agent_sandbox::Sandbox) -> yukioshi_agent_sandbox::Sandbox {
    sandbox
}

/// Starts a child with the given sandbox setting. Inside the sandbox a process reports its pid
/// from its own PID namespace, so a grandchild's reported pid is not the host's pid; the tests of
/// grandchildren therefore run without the sandbox (see the plan file, section 5).
async fn start_with(name: &str, role: &str, setting: Setting) -> (Supervisor, ChildIo) {
    let dir = state_dir(name);
    let layout =
        Layout { home: dir.join("no-home"), backend: dir.clone(), job_tools: dir.join("jobs") };
    let supervisor = Supervisor::start(dir, with_launcher(Sandbox::new(setting, layout)))
        .expect("supervisor starts");
    let io = supervisor.spawn(spec(role)).await.expect("child starts");
    (supervisor, io)
}

#[tokio::test]
async fn direct_child_is_a_member() {
    let (supervisor, io) = start("direct", "sleep").await;
    let child = io.control.pid().expect("child has a pid");
    let members = supervisor.membership();
    assert!(members.contains(identity(child)).expect("answer"));
    io.control.stop(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn grandchild_without_mark_is_a_member() {
    let (supervisor, io) = start_with("grandchild", "parent", Setting::Off).await;
    let grandchild = grandchild_pid(io.stdout).await;
    let members = supervisor.membership();
    assert!(members.contains(identity(grandchild)).expect("answer"));
    io.control.stop(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn grandchild_whose_parent_has_ended_is_a_member() {
    let (supervisor, io) = start_with("orphan", "leader", Setting::Off).await;
    let grandchild = grandchild_pid(io.stdout).await;
    let members = supervisor.membership();
    assert!(members.contains(identity(grandchild)).expect("answer"));
    io.control.stop(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn unrelated_process_is_not_a_member() {
    let (supervisor, io) = start("unrelated", "sleep").await;
    let members = supervisor.membership();
    let own = identity(std::process::id());
    assert!(!members.contains(own).expect("answer"));
    io.control.stop(Duration::from_millis(100)).await;
}
