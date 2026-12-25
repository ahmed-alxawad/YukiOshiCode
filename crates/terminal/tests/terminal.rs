//! End-to-end tests with real holders, a real shell and a small interactive script.

use std::{
    collections::BTreeMap,
    env,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use yukioshi_agent_terminal::{
    AttachInput, AttachOptions, AttachOutput, Exit, Holder, OpenSpec, Output, Size, TAIL_BYTES,
    TerminalInfo, attach, close, list, open, resize,
};

const WAIT: Duration = Duration::from_secs(10);
const SIZE: Size = Size { cols: 80, rows: 24 };

/// Answers the size on every change, and prints READY first. The sleep lets the trap run.
const REDRAW_SCRIPT: &str =
    r#"trap 'stty size' WINCH; printf 'READY\n'; while :; do sleep 0.1; done"#;
/// Echoes every line it reads.
const ECHO_SCRIPT: &str =
    r#"printf 'READY\n'; while IFS= read -r line; do printf 'GOT %s\n' "$line"; done"#;

struct Harness {
    dir: tempfile::TempDir,
    holder: Holder,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let holder = Holder::new(dir.path(), env!("CARGO_BIN_EXE_yukioshi-terminal-holder"))
            .expect("holder");
        Self { dir, holder }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // Best effort: a test that failed may have left terminals behind.
        if let Ok(terminals) = list(&self.holder) {
            for terminal in terminals {
                let _ = close(&self.holder, &terminal.id);
            }
        }
    }
}

fn shell(script: &str, cwd: &Path, size: Size) -> OpenSpec {
    OpenSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: cwd.to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        size,
    }
}

/// Reads the output of an attachment on its own thread, so that a test can wait with a deadline.
fn watch(mut output: AttachOutput) -> Receiver<Output> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(Some(item)) = output.next_output() {
            if sender.send(item).is_err() {
                break;
            }
        }
    });
    receiver
}

/// Collects output until `needle` appears, and returns everything seen.
fn read_until(events: &Receiver<Output>, needle: &str) -> String {
    let deadline = Instant::now() + WAIT;
    let mut seen = String::new();
    while !seen.contains(needle) {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(Output::Data(bytes)) => seen.push_str(&String::from_utf8_lossy(&bytes)),
            // A reader that falls behind is told how much it lost; the output after that still counts.
            Ok(Output::Lost(_)) => {}
            Ok(other) => panic!("expected {needle:?}, got {other:?} after {seen:?}"),
            Err(_) => panic!("timed out waiting for {needle:?}; saw {seen:?}"),
        }
    }
    seen
}

fn attach_to(
    holder: &Holder,
    id: &str,
    size: Size,
    control: bool,
) -> (u64, AttachInput, Receiver<Output>) {
    let attachment = attach(holder, id, AttachOptions { size, control }).expect("attach");
    let replay = attachment.replay_len();
    let (output, input) = attachment.split().expect("split");
    (replay, input, watch(output))
}

fn terminal_with_id(holder: &Holder, id: &str) -> TerminalInfo {
    list(holder)
        .expect("list")
        .into_iter()
        .find(|terminal| terminal.id == id)
        .expect("terminal is listed")
}

fn wait_for_exit(holder: &Holder, id: &str) -> Exit {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(exit) = terminal_with_id(holder, id).exit {
            return exit;
        }
        assert!(Instant::now() < deadline, "the program did not end");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn open_lists_resizes_and_closes_a_terminal() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &shell(REDRAW_SCRIPT, harness.dir.path(), SIZE)).expect("open");
    assert_eq!(info.size, SIZE);
    assert!(info.pid > 0);
    assert!(info.exit.is_none());

    let listed = terminal_with_id(&harness.holder, &info.id);
    assert_eq!(listed.pid, info.pid);

    resize(&harness.holder, &info.id, Size { cols: 100, rows: 30 }).expect("resize");
    assert_eq!(terminal_with_id(&harness.holder, &info.id).size, Size { cols: 100, rows: 30 });

    close(&harness.holder, &info.id).expect("close");
    assert!(
        list(&harness.holder).expect("list").is_empty(),
        "a closed terminal is no longer listed"
    );
}

#[test]
fn attach_types_detach_and_attach_again_with_the_tail() {
    let harness = Harness::new();
    let info = open(&harness.holder, &shell(ECHO_SCRIPT, harness.dir.path(), SIZE)).expect("open");

    let (replay, mut input, events) = attach_to(&harness.holder, &info.id, SIZE, true);
    assert!(replay <= TAIL_BYTES as u64);
    read_until(&events, "READY");
    input.send(b"hello\n").expect("type");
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
    let info = open(&harness.holder, &shell(ECHO_SCRIPT, harness.dir.path(), SIZE)).expect("open");

    let (_, mut first, first_events) = attach_to(&harness.holder, &info.id, SIZE, true);
    read_until(&first_events, "READY");
    first.send(b"one\n").expect("first types");
    read_until(&first_events, "GOT one");

    let (_, mut watcher, watch_events) = attach_to(&harness.holder, &info.id, SIZE, false);
    assert!(watcher.send(b"nope\n").is_err(), "a watcher gets ReadOnly");
    read_until(&watch_events, "GOT one");

    let (_, mut second, second_events) = attach_to(&harness.holder, &info.id, SIZE, true);
    read_until(&second_events, "GOT one");
    second.send(b"two\n").expect("second types");
    read_until(&second_events, "GOT two");
    // The first typist has been taken over; its input must no longer reach the program.
    first.send(b"ignored\n").expect("the send itself still works");
    second.send(b"last\n").expect("second types");
    let seen = read_until(&second_events, "GOT last");
    assert!(!seen.contains("GOT ignored"), "a replaced typist was heard: {seen:?}");
}

#[test]
fn an_attach_with_another_size_makes_the_program_redraw() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &shell(REDRAW_SCRIPT, harness.dir.path(), SIZE)).expect("open");
    let (_, _input, events) =
        attach_to(&harness.holder, &info.id, Size { cols: 90, rows: 20 }, false);
    read_until(&events, "20 90");
}

#[test]
fn an_attach_with_the_same_size_still_makes_the_program_redraw() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &shell(REDRAW_SCRIPT, harness.dir.path(), SIZE)).expect("open");
    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    // Without the one-row nudge no change signal would be sent, and the trap would never print.
    read_until(&events, "24 80");
}

#[test]
fn a_resize_reaches_the_program() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &shell(REDRAW_SCRIPT, harness.dir.path(), SIZE)).expect("open");
    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&events, "READY");
    resize(&harness.holder, &info.id, Size { cols: 100, rows: 30 }).expect("resize");
    read_until(&events, "30 100");
}

#[test]
fn the_end_of_the_program_is_reported_and_its_exit_kept() {
    let harness = Harness::new();
    let info = open(&harness.holder, &shell("printf 'BYE\\n'; exit 3", harness.dir.path(), SIZE))
        .expect("open");

    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&events, "BYE");
    let exited = match events.recv_timeout(WAIT) {
        Ok(Output::Exited(exit)) => exit,
        other => panic!("expected the exit, got {other:?}"),
    };
    assert_eq!(exited, Exit { code: Some(3), signal: None });
    assert_eq!(wait_for_exit(&harness.holder, &info.id), exited);
    close(&harness.holder, &info.id).expect("closing an ended terminal succeeds");
    assert!(list(&harness.holder).expect("list").is_empty());
}

#[test]
fn attaching_after_the_end_shows_the_tail_and_the_exit() {
    let harness = Harness::new();
    let info = open(&harness.holder, &shell("printf 'BYE\\n'; exit 4", harness.dir.path(), SIZE))
        .expect("open");
    assert_eq!(wait_for_exit(&harness.holder, &info.id), Exit { code: Some(4), signal: None });

    let (_, _input, events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&events, "BYE");
    assert_eq!(
        events.recv_timeout(WAIT).ok(),
        Some(Output::Exited(Exit { code: Some(4), signal: None }))
    );
}

#[test]
fn a_slow_client_does_not_hold_up_the_program() {
    let harness = Harness::new();
    let script = "i=0; while [ $i -lt 3000 ]; do printf '%0900d\\n' 0; i=$((i+1)); done; printf 'END\\n'; sleep 30";
    let info = open(&harness.holder, &shell(script, harness.dir.path(), SIZE)).expect("open");

    let (_, _watcher, watch_events) = attach_to(&harness.holder, &info.id, SIZE, false);
    read_until(&watch_events, "END");

    let (replay, _input, slow_events) = attach_to(&harness.holder, &info.id, SIZE, false);
    assert!(replay <= TAIL_BYTES as u64, "at most 1 MB is kept, got {replay}");
    let first = slow_events.recv_timeout(WAIT).expect("the slow client gets something");
    assert!(matches!(first, Output::Data(_) | Output::Lost(_)), "unexpected {first:?}");
}

#[test]
fn a_failed_start_is_an_error_and_leaves_nothing_behind() {
    let harness = Harness::new();
    let missing = OpenSpec {
        program: PathBuf::from("/nonexistent/yukioshi-program"),
        args: Vec::new(),
        cwd: harness.dir.path().to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        size: SIZE,
    };
    let error = open(&harness.holder, &missing).expect_err("the program does not exist");
    assert!(error.to_string().contains("cannot start"), "{error}");
    assert!(list(&harness.holder).expect("list").is_empty());

    let no_folder = OpenSpec { cwd: harness.dir.path().join("absent"), ..missing };
    assert!(open(&harness.holder, &no_folder).is_err());
}

#[test]
fn the_folder_is_private_and_a_stale_socket_is_removed_by_list() {
    use std::os::unix::fs::PermissionsExt;

    let harness = Harness::new();
    let stale = harness.dir.path().join(format!("{}.sock", "0".repeat(32)));
    drop(std::os::unix::net::UnixListener::bind(&stale).expect("a socket file without a holder"));
    assert!(stale.exists());

    assert!(list(&harness.holder).expect("list").is_empty());
    assert!(!stale.exists(), "the stale socket is removed");

    open(&harness.holder, &shell(ECHO_SCRIPT, harness.dir.path(), SIZE)).expect("open");
    let mode = std::fs::metadata(harness.dir.path()).expect("folder").permissions().mode();
    assert_eq!(mode & 0o077, 0, "no one but the user may reach the holders: mode {mode:o}");
}

/// Run by `backend_dies_and_a_new_backend_finds_the_terminal` in a child process.
#[test]
#[ignore = "helper for backend_dies_and_a_new_backend_finds_the_terminal"]
fn backend_helper() {
    let dir = PathBuf::from(env::var_os("YUKIOSHI_TEST_DIR").expect("the parent sets the folder"));
    let holder = Holder::new(&dir, env!("CARGO_BIN_EXE_yukioshi-terminal-holder")).expect("holder");
    let info = open(&holder, &shell(ECHO_SCRIPT, &dir, SIZE)).expect("open");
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

    let (replay, mut input, events) = attach_to(&harness.holder, &id, SIZE, true);
    assert!(replay > 0);
    read_until(&events, "READY");
    input.send(b"after\n").expect("type");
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

fn process_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[test]
fn closing_a_terminal_whose_program_ended_stops_the_jobs_it_left_running() {
    let harness = Harness::new();
    let pid_file = harness.dir.path().join("background.pid");
    // A job that ignores the hang-up, as `nohup` makes one, outlives the shell that started it.
    let script = format!("trap '' HUP; sleep 300 & echo $! > '{}'; exit 0", pid_file.display());
    let info = open(&harness.holder, &shell(&script, harness.dir.path(), SIZE)).expect("open");
    wait_for_exit(&harness.holder, &info.id);
    let background: u32 = std::fs::read_to_string(&pid_file)
        .expect("the program wrote its job id")
        .trim()
        .parse()
        .expect("a pid");

    close(&harness.holder, &info.id).expect("close");
    assert!(!process_running(background), "the background job outlives its terminal");
}

/// Asks `ps` for the state: a zombie has ended, but `kill` still finds it.
fn process_running(pid: u32) -> bool {
    let output =
        Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().expect("ps runs");
    let state = String::from_utf8_lossy(&output.stdout);
    let state = state.trim();
    !state.is_empty() && !state.starts_with('Z')
}
