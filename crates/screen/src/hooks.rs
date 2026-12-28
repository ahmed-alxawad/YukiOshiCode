//! What the parser reports back while it reads a program's output: title, status records, modes
//! the parser does not track itself, and every other OSC sequence.

use crate::status::{self, StatusReport};
use crate::text::{MAX_TITLE_BYTES, clean, truncate};

/// Most status records kept between two calls to `take_status_reports`; the newest are dropped
/// beyond it, so a program that never gets its records read cannot grow memory.
pub const MAX_PENDING_STATUS: usize = 256;

/// Receives every OSC sequence the reader does not handle itself, with its parameters as vt100
/// splits them at ';'. It may not answer on the program's behalf: nothing is written to the PTY.
pub type OscHandler = Box<dyn FnMut(&[&[u8]]) + Send>;

#[derive(Default)]
pub(crate) struct Hooks {
    pub title: String,
    pub title_changed: bool,
    pub statuses: Vec<StatusReport>,
    /// DEC private mode 1004: focus reporting.
    pub focus_reporting: bool,
    /// DEC private mode 2048: in-band size reports.
    pub in_band_resize: bool,
    pub osc_handler: Option<OscHandler>,
}

impl Hooks {
    fn push_status(&mut self, report: StatusReport) {
        if self.statuses.len() < MAX_PENDING_STATUS {
            self.statuses.push(report);
        }
    }
}

impl vt100::Callbacks for Hooks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = truncate(&clean(&String::from_utf8_lossy(title)), MAX_TITLE_BYTES);
        self.title_changed = true;
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if let Some(report) = status::parse(params) {
            self.push_status(report);
        }
        if let Some(handler) = self.osc_handler.as_mut() {
            handler(params);
        }
    }

    fn unhandled_csi(
        &mut self,
        _: &mut vt100::Screen,
        intermediate: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        action: char,
    ) {
        if intermediate != Some(b'?') || !matches!(action, 'h' | 'l') {
            return;
        }
        let on = action == 'h';
        for param in params {
            match param {
                [1004] => self.focus_reporting = on,
                [2048] => self.in_band_resize = on,
                _ => {}
            }
        }
    }
}
