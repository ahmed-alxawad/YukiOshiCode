#![cfg(windows)]

//! End-to-end tests with real holders and ConPTY, and the helper program of this crate.

mod support;

use std::{
    collections::BTreeMap,
    env,
    io::{BufRead, BufReader},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use support::*;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, STILL_ACTIVE},
    Security::{
        Authorization::ConvertStringSidToSidW, DuplicateTokenEx, SECURITY_ATTRIBUTES,
        SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY,
        TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, TokenPrimary,
    },
    System::Threading::{
        CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcess,
        OpenProcessToken, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
        WaitForSingleObject,
    },
};
use yukioshi_agent_terminal::{
    AttachOptions, Exit, Holder, OpenSpec, Output, Size, TAIL_BYTES, attach, close, list, open,
    resize,
};

fn helper(args: &[&str], cwd: &Path, size: Size) -> OpenSpec {
    OpenSpec {
        program: PathBuf::from(env!("CARGO_BIN_EXE_yukioshi-terminal-helper")),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: cwd.to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        size,
        keep_running: false,
    }
}

#[test]
fn open_lists_resizes_and_closes_a_terminal() {
    let harness = Harness::new();
    let info = open(&harness.holder, &helper(&["size"], harness.dir.path(), SIZE)).expect("open");
    assert_eq!(info.size, SIZE);
    assert!(info.pid > 0);
    assert!(info.exit.is_none());
    assert_eq!(terminal_with_id(&harness.holder, &info.id).pid, info.pid);

    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&events, "READY");
    resize(&harness.holder, &info.id, Size { cols: 100, rows: 30 }).expect("resize");
    assert_eq!(terminal_with_id(&harness.holder, &info.id).size, Size { cols: 100, rows: 30 });

    close(&harness.holder, &info.id).expect("close");
    assert!(list(&harness.holder).expect("list").is_empty(), "a closed terminal is not listed");
}

#[test]
fn attach_types_detach_and_attach_again_with_the_tail() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");

    let (replay, mut input, events) = attach_to(&harness.holder, &info.id, SIZE, true);
    assert!(replay <= TAIL_BYTES as u64);
    read_until(&events, "READY");
    input.send(b"hello\r").expect("type");
    read_until(&events, "GOT hello");
    drop(events);
    drop(input);

    let (replay, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    assert!(replay > 0 && replay <= TAIL_BYTES as u64);
    let seen = read_until(&events, "GOT hello");
    assert!(seen.contains("READY"), "the tail holds the earlier output: {seen:?}");
}

#[test]
fn a_watcher_cannot_type_and_a_new_typist_takes_over() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");

    let (_, mut watcher, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&events, "READY");
    assert!(watcher.send(b"nope\r").is_err(), "a watcher cannot type");

    let (_, mut first, first_events) = attach_to(&harness.holder, &info.id, SIZE, true);
    read_until(&first_events, "READY");
    first.send(b"first\r").expect("type");
    read_until(&events, "GOT first");

    let (_, mut second, _second_events) = attach_to(&harness.holder, &info.id, SIZE, true);
    second.send(b"second\r").expect("type");
    let seen = read_until(&events, "GOT second");
    assert!(!seen.contains("GOT nope"), "the watcher's text never reached the program");
}

#[test]
fn two_viewers_both_see_what_the_program_prints() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");

    let (_, _watcher, first) = attach_to(&harness.holder, &info.id, SIZE, false);
    let (_, _other, second) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&first, "READY");
    read_until(&second, "READY");
    let (_, mut typist, _events) = attach_to(&harness.holder, &info.id, SIZE, true);
    typist.send(b"shared\r").expect("type");
    read_until(&first, "GOT shared");
    read_until(&second, "GOT shared");
    close(&harness.holder, &info.id).expect("close");
}

#[test]
fn a_resize_reaches_the_program() {
    let harness = Harness::new();
    let info = open(&harness.holder, &helper(&["size"], harness.dir.path(), SIZE)).expect("open");
    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&events, "SIZE 80 24");

    resize(&harness.holder, &info.id, Size { cols: 120, rows: 40 }).expect("resize");
    read_until(&events, "SIZE 120 40");
}

#[test]
fn the_end_of_the_program_is_reported_and_its_exit_kept() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["exit", "7"], harness.dir.path(), SIZE)).expect("open");
    assert_eq!(wait_for_exit(&harness.holder, &info.id), Exit { code: Some(7), signal: None });
}

#[test]
fn attaching_after_the_end_shows_the_tail_and_the_exit() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["exit", "3"], harness.dir.path(), SIZE)).expect("open");
    wait_for_exit(&harness.holder, &info.id);

    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    let seen = read_until(&events, "BYE");
    assert!(seen.contains("BYE"));
    let exited = events.recv_timeout(WAIT).expect("the exit is reported");
    assert_eq!(exited, Output::Exited(Exit { code: Some(3), signal: None }));
}

#[test]
fn a_client_that_never_reads_does_not_hold_up_the_holder() {
    let harness = Harness::new();
    let info = open(&harness.holder, &helper(&["long", "2700000"], harness.dir.path(), SIZE))
        .expect("open");
    // Attached, but never read: the program's output piles up for this client alone.
    let _stuck = attach(&harness.holder, &info.id, AttachOptions { size: SIZE, control: false })
        .expect("attach");

    let started = Instant::now();
    assert!(list(&harness.holder).expect("list").iter().any(|t| t.id == info.id));
    assert!(started.elapsed() < Duration::from_secs(5), "the holder answers at once");
}

#[test]
fn a_failed_start_is_an_error_and_leaves_nothing_behind() {
    let harness = Harness::new();
    let missing = OpenSpec {
        program: PathBuf::from(r"C:\yukioshi-no-such-program.exe"),
        args: Vec::new(),
        cwd: harness.dir.path().to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        size: SIZE,
        keep_running: false,
    };
    let error = open(&harness.holder, &missing).expect_err("the program does not exist");
    assert!(error.to_string().contains("cannot start"), "{error}");
    assert!(list(&harness.holder).expect("list").is_empty());
}

#[test]
fn a_marker_without_a_holder_is_removed_by_list() {
    let harness = Harness::new();
    let stale = harness.dir.path().join(format!("{}.sock", "0".repeat(16)));
    std::fs::write(&stale, b"").expect("a marker without a holder");

    assert!(list(&harness.holder).expect("list").is_empty());
    assert!(!stale.exists(), "the stale marker is removed");
}

/// The attribute that marks a SID in a token as an integrity level (SE_GROUP_INTEGRITY).
const SE_GROUP_INTEGRITY_ATTRIBUTE: u32 = 0x0000_0020;

/// The helper run as a sandboxed command runs: with a token at low integrity. Returns its exit code.
fn run_at_low_integrity(args: &[&str]) -> u32 {
    let mut token = std::ptr::null_mut();
    let mut low = std::ptr::null_mut();
    let mut primary = std::ptr::null_mut();
    let mut command: Vec<u16> = args
        .iter()
        .map(|arg| format!("\"{arg}\""))
        .collect::<Vec<_>>()
        .join(" ")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let program: Vec<u16> = std::ffi::OsStr::new(args[0]).encode_wide().chain(Some(0)).collect();
    // SAFETY: each call gets valid out pointers, and the handles and memory are freed below.
    unsafe {
        assert_ne!(
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY,
                &mut token,
            ),
            0,
            "open own token"
        );
        assert_ne!(
            DuplicateTokenEx(token, 0, std::ptr::null(), 0, TokenPrimary, &mut primary),
            0,
            "duplicate token"
        );
        let sid_text: Vec<u16> = "S-1-16-4096".encode_utf16().chain(Some(0)).collect();
        assert_ne!(ConvertStringSidToSidW(sid_text.as_ptr(), &mut low), 0, "low sid");
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES { Sid: low, Attributes: SE_GROUP_INTEGRITY_ATTRIBUTE },
        };
        assert_ne!(
            SetTokenInformation(
                primary,
                TokenIntegrityLevel,
                (&raw const label).cast(),
                std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32,
            ),
            0,
            "lower the token"
        );
        let mut startup: STARTUPINFOW = std::mem::zeroed();
        startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut info: PROCESS_INFORMATION = std::mem::zeroed();
        assert_ne!(
            CreateProcessAsUserW(
                primary,
                program.as_ptr(),
                command.as_mut_ptr(),
                std::ptr::null::<SECURITY_ATTRIBUTES>(),
                std::ptr::null::<SECURITY_ATTRIBUTES>(),
                0,
                0,
                std::ptr::null(),
                std::ptr::null(),
                &startup,
                &mut info,
            ),
            0,
            "start at low integrity"
        );
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
        CloseHandle(primary);
        CloseHandle(token);
        LocalFree(low);
        code
    }
}

#[test]
fn a_low_integrity_program_cannot_connect_and_a_normal_one_can() {
    let harness = Harness::new();
    let info = open(&harness.holder, &helper(&["sleep"], harness.dir.path(), SIZE)).expect("open");
    let pipe = format!(r"\\.\pipe\yukioshi-terminal-{}", info.id);
    let exe = env!("CARGO_BIN_EXE_yukioshi-terminal-helper");

    let normal = Command::new(exe).args(["connect", &pipe]).status().expect("run the helper");
    assert_eq!(normal.code(), Some(0), "a program at medium integrity connects");

    assert_eq!(
        run_at_low_integrity(&[exe, "connect", &pipe]),
        3,
        "a low-integrity program is refused"
    );
    assert!(list(&harness.holder).expect("list").iter().any(|t| t.id == info.id));
}

#[test]
fn closing_a_terminal_ends_every_process_it_started() {
    let harness = Harness::new();
    let pid_file = harness.dir.path().join("child.pid");
    let pid_path = pid_file.display().to_string();
    let info =
        open(&harness.holder, &helper(&["spawn-child", &pid_path], harness.dir.path(), SIZE))
            .expect("open");
    let child = read_pid_file(&pid_file);
    assert!(process_alive(child), "the child runs before the close");

    close(&harness.holder, &info.id).expect("close");
    assert!(wait_until_gone(child), "the child ends with its terminal");
}

/// Run by `backend_dies_and_a_new_backend_finds_the_terminal` in a child process.
#[test]
#[ignore = "helper for backend_dies_and_a_new_backend_finds_the_terminal"]
fn backend_helper() {
    let dir = PathBuf::from(env::var_os("YUKIOSHI_TEST_DIR").expect("the parent sets the folder"));
    let holder = Holder::new(&dir, env!("CARGO_BIN_EXE_yukioshi-terminal-holder")).expect("holder");
    let info = open(&holder, &helper(&["ready-echo"], &dir, SIZE)).expect("open");
    println!("TERMINAL {}", info.id);
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

#[test]
fn backend_dies_and_a_new_backend_finds_the_terminal() {
    let harness = Harness::new();
    let mut backend = spawn_backend(harness.dir.path());
    let id = read_terminal_id(&mut backend);
    backend.kill().expect("kill the backend");
    backend.wait().expect("reap the backend");

    let found = terminal_with_id(&harness.holder, &id);
    assert!(process_alive(found.pid), "the program lives on without its backend");

    // The program prints READY some time after it starts, which can be after the backend is gone.
    // Attach again until the holder has recorded output, and show what each attach saw.
    let deadline = Instant::now() + WAIT;
    let (replay, mut input, events) = loop {
        let (replay, input, events) = attach_to(&harness.holder, &id, SIZE, true);
        println!("attach replay length {replay}");
        if replay > 0 || Instant::now() >= deadline {
            break (replay, input, events);
        }
        drop((input, events));
        thread::sleep(Duration::from_millis(50));
    };
    assert!(replay > 0, "the holder recorded no output for the new backend");
    read_until(&events, "READY");
    input.send(b"after\r").expect("type");
    read_until(&events, "GOT after");
}

fn spawn_backend(dir: &Path) -> Child {
    let mut command = Command::new(env::current_exe().expect("test binary"));
    command
        .args(["--exact", "backend_helper", "--ignored", "--nocapture"])
        .env("YUKIOSHI_TEST_DIR", dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.spawn().expect("start the backend helper")
}

fn read_terminal_id(backend: &mut Child) -> String {
    let stdout = backend.stdout.take().expect("piped stdout");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(id) = line.strip_prefix("TERMINAL ") {
                let _ = sender.send(id.to_string());
                return;
            }
        }
    });
    receiver.recv_timeout(WAIT).expect("the backend prints the terminal id")
}

fn read_pid_file(path: &Path) -> u32 {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse()
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "the program wrote its child's pid");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the process exists and has not ended.
fn process_alive(pid: u32) -> bool {
    // SAFETY: opening a process by id has no preconditions; the handle is closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = 0u32;
    // SAFETY: the handle is open and `code` is a valid out pointer.
    let read = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: the handle was opened above and is closed once.
    unsafe { CloseHandle(handle) };
    read != 0 && code == STILL_ACTIVE as u32
}

fn wait_until_gone(pid: u32) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}
