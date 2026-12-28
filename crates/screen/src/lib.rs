//! Reads what a terminal shows: the text, colours, cursor, modes and title that a program's output
//! leaves on the screen, in pure Rust. Parsing is done by vt100 (MIT); this crate keeps the
//! interface of Herdr's libghostty-vt wrapper where it makes sense, so that Herdr's modules can use
//! it with few changes (see README.md).
//!
//! Adapted from herdr-core (Apache-2.0, github.com/herdrdev/herdr-core at b7a5ad18f4c9), file
//! crates/ghostty-vt/src/lib.rs: the public signatures and doc comments of the wrapper. Changed:
//! the parsing is done by vt100 instead of libghostty-vt, so the code behind the interface is new.
//!
//! The reader never answers a query, opens a link or touches the clipboard. Every OSC sequence it
//! does not handle goes to the handler set with `set_osc_handler`, and the caller decides.
//!
//! Limits: a screen is at most `MAX_SIZE` cells on each side, scrollback is budgeted in bytes up to
//! `MAX_SCROLLBACK_BYTES`, titles and status fields are cut to fixed lengths, status records queue
//! up to `MAX_PENDING_STATUS`, and vt100 cuts any OSC sequence longer than 1024 bytes.

mod hooks;
mod status;
mod text;

#[cfg(test)]
mod tests;

use std::num::NonZeroU16;

pub use hooks::{MAX_PENDING_STATUS, OscHandler};
pub use status::StatusReport;
pub use text::{CellView, Color, Line, MAX_FIELD_BYTES, MAX_TITLE_BYTES};

use hooks::Hooks;

/// Largest screen side accepted; larger requests are cut to this.
pub const MAX_SIZE: u16 = 1000;

/// Largest scrollback budget accepted, in bytes.
pub const MAX_SCROLLBACK_BYTES: usize = 64 << 20;

/// vt100 keeps 32 bytes per cell; a scrollback byte budget is turned into rows with it.
const CELL_BYTES: usize = 32;

/// Where the cursor is and whether it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub visible: bool,
}

/// One terminal screen with its scrollback. Feed it the bytes of a program's output in any split.
pub struct Terminal {
    parser: vt100::Parser<Hooks>,
}

impl Terminal {
    /// A screen of `cols` by `rows` cells with a scrollback of about `scrollback_bytes`. Sizes
    /// below 1 become 1 and sizes above `MAX_SIZE` become `MAX_SIZE`.
    pub fn new(cols: u16, rows: u16, scrollback_bytes: usize) -> Terminal {
        let (cols, rows) = clamp_size(cols, rows);
        let scrollback_rows =
            scrollback_bytes.min(MAX_SCROLLBACK_BYTES) / (usize::from(cols) * CELL_BYTES);
        let parser = vt100::Parser::new_with_callbacks(
            nonzero(rows),
            nonzero(cols),
            scrollback_rows,
            Hooks::default(),
        );
        Terminal { parser }
    }

    /// Feeds program output. Any byte sequence and any split of it is accepted.
    pub fn write(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    /// Sets the handler for OSC sequences the reader does not handle itself (OSC 7501 is also
    /// kept as status records).
    pub fn set_osc_handler(&mut self, handler: OscHandler) {
        self.parser.callbacks_mut().osc_handler = Some(handler);
    }

    /// OSC 7501 records received since the last call, in order.
    pub fn take_status_reports(&mut self) -> Vec<StatusReport> {
        std::mem::take(&mut self.parser.callbacks_mut().statuses)
    }

    /// Whether the title changed since the last call.
    pub fn take_title_changed(&mut self) -> bool {
        std::mem::take(&mut self.parser.callbacks_mut().title_changed)
    }

    /// The window title the program set; empty when it set none.
    pub fn title(&self) -> String {
        self.parser.callbacks().title.clone()
    }

    /// Columns and rows.
    pub fn size(&self) -> (u16, u16) {
        let (rows, cols) = self.parser.screen().size();
        (cols.get(), rows.get())
    }

    /// Changes the size. The screen is cut or padded; lines are not re-wrapped.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_size(cols, rows);
        self.parser.set_size(nonzero(rows), nonzero(cols));
    }

    pub fn cursor(&self) -> Cursor {
        let screen = self.parser.screen();
        let (row, col) = screen.cursor_position();
        Cursor { col, row, visible: !screen.hide_cursor() }
    }

    /// Whether the alternate screen is in use.
    pub fn alt_screen(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    /// Whether a DEC private mode is on. Covers the modes that matter for driving a program:
    /// 1 (application cursor keys), 25 (cursor visible), 47/1047/1049 (alternate screen), 9, 1000,
    /// 1002, 1003 (mouse, the protocol the program chose), 1006 (SGR mouse encoding), 2004
    /// (bracketed paste), 1004 (focus reporting) and 2048 (in-band size reports). Others read off.
    pub fn dec_mode(&self, mode: u16) -> bool {
        let screen = self.parser.screen();
        let hooks = self.parser.callbacks();
        match mode {
            1 => screen.application_cursor(),
            25 => !screen.hide_cursor(),
            47 | 1047 | 1049 => screen.alternate_screen(),
            9 => screen.mouse_protocol_mode() == vt100::MouseProtocolMode::Press,
            1000 => screen.mouse_protocol_mode() == vt100::MouseProtocolMode::PressRelease,
            1002 => screen.mouse_protocol_mode() == vt100::MouseProtocolMode::ButtonMotion,
            1003 => screen.mouse_protocol_mode() == vt100::MouseProtocolMode::AnyMotion,
            1006 => screen.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr,
            2004 => screen.bracketed_paste(),
            1004 => hooks.focus_reporting,
            2048 => hooks.in_band_resize,
            _ => false,
        }
    }

    /// The visible screen, one row per line, each padded to the screen width.
    pub fn screen_rows(&self) -> Vec<String> {
        self.screen_lines().iter().map(Line::text).collect()
    }

    /// The visible screen with the style of every cell.
    pub fn screen_lines(&self) -> Vec<Line> {
        let screen = self.parser.screen();
        let (cols, rows) = self.size();
        (0..rows).map(|row| text::line(screen, row, cols)).collect()
    }

    /// The scrollback, oldest line first, with the style of every cell. Reads a copy of the
    /// screen, so the live view is not moved.
    pub fn history_lines(&self) -> Vec<Line> {
        let mut screen = self.parser.screen().clone();
        let (cols, rows) = self.size();
        let rows = usize::from(rows);
        let history = screen.scrollback_len();
        let mut lines = Vec::with_capacity(history);
        for top in (0..history).step_by(rows) {
            // With the view scrolled back by `history - top`, view row r is history line top + r.
            screen.set_scrollback(history - top);
            for row in 0..rows.min(history - top) {
                lines.push(text::line(&screen, row as u16, cols));
            }
        }
        lines
    }

    /// The scrollback and the visible screen as text. Soft-wrapped lines are joined, trailing
    /// spaces and blank lines at the end are dropped, and control characters never appear.
    pub fn plain_text(&self) -> String {
        let mut rows: Vec<String> = Vec::new();
        let mut joins_previous = false;
        for line in self.history_lines().iter().chain(self.screen_lines().iter()) {
            let text = line.text();
            let text = text.trim_end();
            match rows.last_mut() {
                Some(last) if joins_previous => last.push_str(text),
                _ => rows.push(text.to_string()),
            }
            joins_previous = line.wrapped;
        }
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows.join("\n")
    }

    /// Bytes that redraw this screen on a fresh terminal of the same size: the last `history`
    /// scrollback lines as plain text (main screen only), then the screen with its cursor, colours,
    /// input modes, title, and the modes that are not part of the screen state (1004, 2048).
    /// Synchronised output (2026) is not replayed. Does not change this terminal.
    pub fn paint(&self, history: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if self.alt_screen() {
            out.extend_from_slice(b"\x1b[?1049h");
        } else {
            let lines = self.history_lines();
            let shown = &lines[lines.len().saturating_sub(history)..];
            for line in shown {
                out.extend_from_slice(line.text().trim_end().as_bytes());
                if !line.wrapped {
                    out.extend_from_slice(b"\r\n");
                }
            }
            if !shown.is_empty() {
                // Scroll the lines just written into the viewer's scrollback before the redraw.
                out.extend(b"\r\n".repeat(usize::from(self.size().1)));
            }
        }
        out.extend_from_slice(self.parser.screen().state_formatted().as_bytes());
        let hooks = self.parser.callbacks();
        if !hooks.title.is_empty() {
            out.extend_from_slice(format!("\x1b]2;{}\x07", hooks.title).as_bytes());
        }
        for (on, mode) in [(hooks.focus_reporting, 1004), (hooks.in_band_resize, 2048)] {
            if on {
                out.extend_from_slice(format!("\x1b[?{mode}h").as_bytes());
            }
        }
        out
    }
}

fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(1, MAX_SIZE), rows.clamp(1, MAX_SIZE))
}

fn nonzero(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value).unwrap_or(NonZeroU16::MIN)
}
