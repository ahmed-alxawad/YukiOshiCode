// Adapted from Herdr, crates/ghostty-vt/src/lib.rs (Apache-2.0, Herdr's LICENSE; source at
// commit b7a5ad1 of the herdr-core copy). Kept: the StatusReport fields, their meaning and the
// words a program may send. Changed: the record is parsed here from the OSC parameters that vt100
// splits at ';' (libghostty decoded it in its own callback), and strings are limited and cleaned.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::text::{MAX_FIELD_BYTES, clean, truncate};

const OSC_NUMBER: &[u8] = b"7501";
const STATES: [&str; 6] = ["idle", "working", "done", "blocked", "error", "clear"];
const KINDS: [&str; 3] = ["permission", "question", "auth"];

/// One OSC 7501 report, exactly as the program sent it (strings decoded).
#[derive(Clone, Debug, PartialEq)]
pub struct StatusReport {
    /// idle, working, done, blocked, error, or clear (remove records).
    pub state: &'static str,
    /// permission, question or auth, only when blocked and said.
    pub kind: Option<&'static str>,
    /// 0..=100, only for working and blocked when sent.
    pub progress: Option<u8>,
    /// Empty for the root record.
    pub id: String,
    pub app: String,
    pub title: String,
    pub message: String,
}

/// Parses the parameters of an OSC sequence, as vt100 splits them, when they are a 7501 record.
/// Records with an unknown or missing state are ignored, as before.
pub(crate) fn parse(params: &[&[u8]]) -> Option<StatusReport> {
    if params.first()? != &OSC_NUMBER {
        return None;
    }
    let body = params[1..].join(&b';');
    let mut report = StatusReport {
        state: "",
        kind: None,
        progress: None,
        id: String::new(),
        app: String::new(),
        title: String::new(),
        message: String::new(),
    };
    let mut state = None;
    for field in body.split(|byte| *byte == b':') {
        let Some(eq) = field.iter().position(|byte| *byte == b'=') else { continue };
        let (key, value) = (&field[..eq], &field[eq + 1..]);
        match key {
            b"state" => state = word(&STATES, value),
            b"kind" => report.kind = word(&KINDS, value),
            b"progress" => report.progress = progress(value),
            b"id" => report.id = clean_field(value),
            b"app" => report.app = clean_field(value),
            b"title" => report.title = base64_field(value),
            b"msg" => report.message = base64_field(value),
            _ => {}
        }
    }
    report.state = state?;
    Some(report)
}

fn word(words: &[&'static str], value: &[u8]) -> Option<&'static str> {
    words.iter().copied().find(|word| word.as_bytes() == value)
}

fn progress(value: &[u8]) -> Option<u8> {
    std::str::from_utf8(value).ok()?.parse::<u8>().ok().filter(|percent| *percent <= 100)
}

fn clean_field(value: &[u8]) -> String {
    truncate(&clean(&String::from_utf8_lossy(value)), MAX_FIELD_BYTES)
}

fn base64_field(value: &[u8]) -> String {
    match STANDARD.decode(value) {
        Ok(bytes) => truncate(&clean(&String::from_utf8_lossy(&bytes)), MAX_FIELD_BYTES),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_without_a_known_state_is_ignored() {
        assert_eq!(parse(&[b"7501", b"state=bogus"]), None);
        assert_eq!(parse(&[b"7501", b"progress=4"]), None);
        assert_eq!(parse(&[b"2", b"state=idle"]), None);
    }

    #[test]
    fn progress_is_kept_only_within_a_percent() {
        let report = parse(&[b"7501", b"state=working:progress=101"]).unwrap();
        assert_eq!(report.progress, None);
        let report = parse(&[b"7501", b"state=working:progress=100"]).unwrap();
        assert_eq!(report.progress, Some(100));
    }

    #[test]
    fn strings_are_decoded_and_stripped_of_control_characters() {
        let report =
            parse(&[b"7501", b"state=blocked:msg=QXBwbHk/:title=YQ==:app=x\x01y"]).unwrap();
        assert_eq!(report.message, "Apply?");
        assert_eq!(report.title, "a");
        assert_eq!(report.app, "xy");
    }
}
