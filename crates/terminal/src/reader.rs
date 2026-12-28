//! Reads what a terminal shows. A reader attaches to the terminal like any client and feeds the
//! output, the replay first and then what comes live, into a screen of the same size. Nothing is
//! written back to the program. It exists only while its owner holds it; dropping it ends the
//! attachment.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use yukioshi_agent_screen::{Cursor, Terminal};

use crate::{
    AttachOptions, AttachOutput, Exit, Holder, Output, Result, Size, Stopper, attach,
    status::{Status, Statuses},
};

/// Scrollback a reader keeps, in bytes of screen cells. The same as the holder's output tail.
const SCROLLBACK_BYTES: usize = crate::TAIL_BYTES;
/// Most lines one read returns, and most lines kept to tell what was read before.
pub const MAX_LINES: usize = 1000;
/// Most bytes one read returns.
pub const MAX_BYTES: usize = 64 << 10;
/// Lines that must match, in a row, to find the place where the last read stopped.
const MATCH_LINES: usize = 8;

/// How much of the screen one read returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOptions {
    /// Newest lines to return, counting the scrollback and the visible screen. Capped at `MAX_LINES`.
    pub lines: usize,
    /// Most bytes of text to return; the newest are kept. Capped at `MAX_BYTES`.
    pub bytes: usize,
    /// Return only the lines that appeared since the last read, on this reader.
    pub only_new: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self { lines: 50, bytes: 8 << 10, only_new: false }
    }
}

/// What a reader shows at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenText {
    /// The lines chosen by the options, joined by newlines. Control characters never appear.
    pub text: String,
    /// Some lines or bytes were left out, or lines were lost before the last read.
    pub truncated: bool,
    /// Only with `only_new`: the last read's place was not found, so the text may repeat.
    pub resynced: bool,
    pub cursor: Cursor,
    pub title: String,
    pub size: Size,
    /// Output the holder dropped because the reader fell behind.
    pub lost_bytes: u64,
    /// Set once the program has ended.
    pub exit: Option<Exit>,
    /// Set when the connection to the holder failed; the text stops growing then.
    pub error: Option<String>,
    /// The state the program reported with OSC 7501, if any. A hint for the terminal only: jobs
    /// keep their state from the JSON interfaces.
    pub status: Option<Status>,
    /// Finished turns of the program, as its root status counts them.
    pub status_turn: u64,
    /// When the active status last changed, in milliseconds since the Unix epoch.
    pub status_since_ms: Option<u64>,
}

/// A screen fed by one attachment to a terminal. Create it with `open_reader`.
pub struct Reader {
    shared: Arc<Mutex<Shared>>,
    stopper: Stopper,
    /// The last lines returned by a read, to find what is new.
    seen: Vec<String>,
}

struct Shared {
    screen: Terminal,
    statuses: Statuses,
    lost_bytes: u64,
    exit: Option<Exit>,
    error: Option<String>,
}

/// Attaches to terminal `id` without the right to type, and starts reading its output. The
/// terminal is shown at `size`; the attach asks the program to redraw, as any attach does.
pub fn open_reader(holder: &Holder, id: &str, size: Size) -> Result<Reader> {
    let attachment = attach(holder, id, AttachOptions { size, control: false })?;
    let (output, _input) = attachment.split()?;
    let stopper = output.stopper()?;
    let shared = Arc::new(Mutex::new(Shared {
        screen: Terminal::new(size.cols, size.rows, SCROLLBACK_BYTES),
        statuses: Statuses::default(),
        lost_bytes: 0,
        exit: None,
        error: None,
    }));
    let feed = Arc::clone(&shared);
    thread::Builder::new()
        .name("terminal-reader".into())
        .spawn(move || feed_from(output, &feed))?;
    Ok(Reader { shared, stopper, seen: Vec::new() })
}

impl Reader {
    /// What the screen shows now, as far as the output received so far goes. Records this read
    /// as the last one for `only_new`.
    pub fn read(&mut self, options: &ReadOptions) -> ScreenText {
        let shared = lock(&self.shared);
        let (cols, rows) = shared.screen.size();
        let lines: Vec<String> = shared.screen.plain_text().lines().map(String::from).collect();
        let (start, resynced) = match (options.only_new, self.seen.is_empty()) {
            (false, _) | (true, true) => (0, false),
            (true, false) => match unseen_start(&lines, &self.seen) {
                Some(start) => (start, false),
                None => (0, true),
            },
        };
        let (text, truncated) = select(&lines[start..], options);
        self.seen = lines[lines.len().saturating_sub(MAX_LINES)..].to_vec();
        ScreenText {
            text,
            truncated,
            resynced,
            cursor: shared.screen.cursor(),
            title: shared.screen.title(),
            size: Size { cols, rows },
            lost_bytes: shared.lost_bytes,
            exit: shared.exit,
            error: shared.error.clone(),
            status: shared.statuses.active().cloned(),
            status_turn: shared.statuses.turn(),
            status_since_ms: shared.statuses.since_ms(),
        }
    }
}

impl Reader {
    /// Follows a resize of the terminal, made with `resize`. The screen is cut or padded, as
    /// vt100 does; long lines are not wrapped again.
    pub fn resize(&mut self, size: Size) {
        lock(&self.shared).screen.resize(size.cols, size.rows);
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // A stop fails only when the connection is already gone, which is the state wanted here.
        let _ = self.stopper.stop();
    }
}

/// Where the lines after the last read start: after the place where the last few lines the
/// reader returned appear again. `None` when they cannot be found.
fn unseen_start(lines: &[String], seen: &[String]) -> Option<usize> {
    let tail = &seen[seen.len().saturating_sub(MATCH_LINES)..];
    (tail.len().saturating_sub(1)..lines.len())
        .rev()
        .find(|&end| lines[end + 1 - tail.len()..=end] == *tail)
        .map(|end| end + 1)
}

/// The newest lines within the options, joined. Reports whether any were left out.
fn select(lines: &[String], options: &ReadOptions) -> (String, bool) {
    let max_lines = options.lines.min(MAX_LINES);
    let max_bytes = options.bytes.min(MAX_BYTES);
    let shown = &lines[lines.len().saturating_sub(max_lines)..];
    let mut truncated = shown.len() < lines.len();
    let mut text = shown.join("\n");
    if text.len() > max_bytes {
        let mut cut = text.len() - max_bytes;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.drain(..cut);
        truncated = true;
    }
    (text, truncated)
}

/// Runs on the reader's own thread until the attachment ends.
fn feed_from(mut output: AttachOutput, shared: &Mutex<Shared>) {
    loop {
        let next = output.next_output();
        let mut shared = lock(shared);
        match next {
            Ok(Some(Output::Data(bytes))) => {
                shared.screen.write(&bytes);
                for report in shared.screen.take_status_reports() {
                    shared.statuses.apply(&report);
                }
            }
            Ok(Some(Output::Lost(bytes))) => {
                shared.lost_bytes = shared.lost_bytes.saturating_add(bytes)
            }
            Ok(Some(Output::Exited(exit))) => {
                shared.exit = Some(exit);
                shared.statuses.reset();
                return;
            }
            Ok(None) => return,
            Err(error) => {
                shared.error = Some(error.to_string());
                return;
            }
        }
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn the_unseen_lines_start_after_the_last_read_lines() {
        let seen = lines(&["a", "b", "c"]);
        assert_eq!(unseen_start(&lines(&["a", "b", "c", "d"]), &seen), Some(3));
        // A line that repeats later does not move the place: the whole run has to match.
        assert_eq!(unseen_start(&lines(&["x", "c", "a", "b", "c"]), &seen), Some(5));
        assert_eq!(unseen_start(&lines(&["z", "q"]), &seen), None);
    }

    #[test]
    fn select_keeps_the_newest_lines_within_both_limits() {
        let text = lines(&["one", "two", "three"]);
        let by_lines = ReadOptions { lines: 2, bytes: 100, only_new: false };
        assert_eq!(select(&text, &by_lines), ("two\nthree".to_string(), true));
        let by_bytes = ReadOptions { lines: 10, bytes: 4, only_new: false };
        assert_eq!(select(&text, &by_bytes), ("hree".to_string(), true));
        let all = ReadOptions { lines: 10, bytes: 100, only_new: false };
        assert_eq!(select(&text, &all), ("one\ntwo\nthree".to_string(), false));
    }

    #[test]
    fn select_cuts_bytes_at_a_character_boundary() {
        let text = lines(&["ééé"]);
        let by_bytes = ReadOptions { lines: 10, bytes: 3, only_new: false };
        assert_eq!(select(&text, &by_bytes), ("é".to_string(), true));
    }
}
