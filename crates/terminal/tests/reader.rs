//! The screen reader on real holders: it reads what a program shows, including what was printed
//! before it attached, and what the program prints after.

#[allow(dead_code)]
mod support;

use support::*;

// Typed lines end with CR, as a real Enter does: on Windows the console line discipline
// (ConPTY, cooked mode) ends a line at CR only, so LF alone leaves the program waiting.
// Linux maps CR to NL on a terminal (ICRNL), so the same bytes work there.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use yukioshi_agent_terminal::{
    OpenSpec, ReadOptions, Reader, ScreenText, Size, close, open, open_reader, resize,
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

/// Reads the screen until `needle` shows up. Polls, but gives up after `WAIT`.
fn wait_for_text(reader: &mut Reader, needle: &str) -> ScreenText {
    let deadline = Instant::now() + WAIT;
    loop {
        let screen = reader.read(&ReadOptions::default());
        if screen.text.contains(needle) {
            return screen;
        }
        assert!(Instant::now() < deadline, "timed out; the screen shows {:?}", screen.text);
        thread::sleep(Duration::from_millis(10));
    }
}

/// Reads only what is new until `needle` shows up.
fn wait_for_new_text(reader: &mut Reader, needle: &str) -> ScreenText {
    let only_new = ReadOptions { only_new: true, ..ReadOptions::default() };
    let deadline = Instant::now() + WAIT;
    loop {
        let screen = reader.read(&only_new);
        if screen.text.contains(needle) {
            return screen;
        }
        assert!(Instant::now() < deadline, "timed out; the new text is {:?}", screen.text);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn reader_shows_the_replay_and_the_output_after_attaching() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");
    // The program prints READY before anyone attaches; the reader must still see it.
    let mut reader = open_reader(&harness.holder, &info.id, SIZE).expect("reader");
    wait_for_text(&mut reader, "READY");

    let (_, mut input, _) = attach_to(&harness.holder, &info.id, SIZE, true);
    input.send(b"hello\r").expect("type");
    let screen = wait_for_text(&mut reader, "GOT hello");

    assert_eq!(screen.size, SIZE);
    assert_eq!(screen.lost_bytes, 0);
    assert_eq!(screen.exit, None);
    assert_eq!(screen.error, None);
    assert!(screen.text.lines().any(|line| line == "GOT hello"), "{:?}", screen.text);
    close(&harness.holder, &info.id).expect("close");
}

#[test]
fn read_keeps_the_newest_lines_within_the_limits() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");
    let mut reader = open_reader(&harness.holder, &info.id, SIZE).expect("reader");
    let (_, mut input, _) = attach_to(&harness.holder, &info.id, SIZE, true);
    for n in 1..=30 {
        input.send(format!("line {n}\r").as_bytes()).expect("type");
    }
    wait_for_text(&mut reader, "GOT line 30");

    let by_lines = reader.read(&ReadOptions { lines: 5, bytes: 1024, only_new: false });
    // The terminal echoes each typed line too, so only the count and the newest line are fixed.
    assert_eq!(by_lines.text.lines().count(), 5, "{:?}", by_lines.text);
    assert!(by_lines.text.ends_with("GOT line 30"), "{:?}", by_lines.text);
    assert!(by_lines.truncated);

    let by_bytes = reader.read(&ReadOptions { lines: 100, bytes: 16, only_new: false });
    assert!(by_bytes.text.len() <= 16, "{:?}", by_bytes.text);
    assert!(by_bytes.text.ends_with("GOT line 30"), "{:?}", by_bytes.text);
    assert!(by_bytes.truncated);
    close(&harness.holder, &info.id).expect("close");
}

#[test]
fn only_new_gives_what_appeared_since_the_last_read() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");
    let mut reader = open_reader(&harness.holder, &info.id, SIZE).expect("reader");
    wait_for_text(&mut reader, "READY");

    let (_, mut input, _) = attach_to(&harness.holder, &info.id, SIZE, true);
    input.send(b"a\r").expect("type");
    let new = wait_for_new_text(&mut reader, "GOT a");
    assert!(!new.text.contains("READY"), "{:?}", new.text);

    let again = reader.read(&ReadOptions { only_new: true, ..ReadOptions::default() });
    assert_eq!(again.text, "", "nothing appeared since the last read");
    close(&harness.holder, &info.id).expect("close");
}

#[test]
fn reader_keeps_the_status_the_program_reports() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-status"], harness.dir.path(), SIZE)).expect("open");
    let mut reader = open_reader(&harness.holder, &info.id, SIZE).expect("reader");
    wait_for_text(&mut reader, "READY");
    assert_eq!(reader.read(&ReadOptions::default()).status, None);

    let (_, mut input, _) = attach_to(&harness.holder, &info.id, SIZE, true);
    for state in ["working", "done"] {
        input.send(format!("{state}\r").as_bytes()).expect("type");
        let deadline = Instant::now() + WAIT;
        loop {
            let screen = reader.read(&ReadOptions::default());
            if screen.status.as_ref().is_some_and(|status| status.state == state) {
                break;
            }
            assert!(Instant::now() < deadline, "no {state} status; {:?}", screen.status);
            thread::sleep(Duration::from_millis(10));
        }
    }
    close(&harness.holder, &info.id).expect("close");
}

#[test]
fn reader_follows_a_resize_of_its_terminal() {
    let harness = Harness::new();
    let info =
        open(&harness.holder, &helper(&["ready-echo"], harness.dir.path(), SIZE)).expect("open");
    let mut reader = open_reader(&harness.holder, &info.id, SIZE).expect("reader");
    wait_for_text(&mut reader, "READY");

    let smaller = Size { cols: 40, rows: 10 };
    resize(&harness.holder, &info.id, smaller).expect("resize");
    reader.resize(smaller);
    assert_eq!(reader.read(&ReadOptions::default()).size, smaller);
    close(&harness.holder, &info.id).expect("close");
}
