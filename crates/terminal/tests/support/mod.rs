//! Helpers shared by the end-to-end tests of every platform.

use std::{
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use yukioshi_agent_terminal::{
    AttachInput, AttachOptions, AttachOutput, Exit, Holder, Output, Size, TerminalInfo, attach,
    close, list,
};

pub const WAIT: Duration = Duration::from_secs(30);
pub const SIZE: Size = Size { cols: 80, rows: 24 };

pub struct Harness {
    pub dir: tempfile::TempDir,
    pub holder: Holder,
}

impl Harness {
    pub fn new() -> Self {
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

/// Reads the output of an attachment on its own thread, so that a test can wait with a deadline.
pub fn watch(mut output: AttachOutput) -> Receiver<Output> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        loop {
            match output.next_output() {
                Ok(Some(item)) => {
                    if sender.send(item).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                // Shown with the test's output: the assertion only sees that the channel closed.
                Err(error) => {
                    eprintln!("the attachment ended: {error}");
                    break;
                }
            }
        }
    });
    receiver
}

/// Collects output until `needle` appears, and returns everything seen.
pub fn read_until(events: &Receiver<Output>, needle: &str) -> String {
    let deadline = Instant::now() + WAIT;
    let mut seen = String::new();
    // The raw bytes and the lost count are kept for the failure message, escaped by Debug.
    let mut raw: Vec<u8> = Vec::new();
    let mut lost: u64 = 0;
    while !seen.contains(needle) {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(Output::Data(bytes)) => {
                seen.push_str(&String::from_utf8_lossy(&bytes));
                raw.extend_from_slice(&bytes);
            }
            // A reader that falls behind is told how much it lost; the output after that still counts.
            Ok(Output::Lost(count)) => lost = lost.saturating_add(count),
            Ok(other) => panic!("expected {needle:?}, got {other:?} after {seen:?}"),
            Err(error) => panic!(
                "no more output ({error:?}) while waiting for {needle:?}; saw {seen:?}; raw bytes {raw:?}; lost {lost}"
            ),
        }
    }
    seen
}

pub fn attach_to(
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

pub fn terminal_with_id(holder: &Holder, id: &str) -> TerminalInfo {
    list(holder)
        .expect("list")
        .into_iter()
        .find(|terminal| terminal.id == id)
        .expect("terminal is listed")
}

pub fn wait_for_exit(holder: &Holder, id: &str) -> Exit {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(exit) = terminal_with_id(holder, id).exit {
            return exit;
        }
        assert!(Instant::now() < deadline, "the program did not end");
        thread::sleep(Duration::from_millis(20));
    }
}
