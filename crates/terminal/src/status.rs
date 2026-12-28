// Adapted from Herdr, crates/herdr-core/src/status.rs (Apache-2.0; herdr-core at commit
// b7a5ad18f4c9, notice in the repository's LICENSE). Kept: the record fields, the rules for a
// report, `clear` and the record limit, the active-record rule (a blocked child counts when no root
// record exists) and the turn count. Changed: the state lives in a `Statuses` value owned by the
// reader instead of Herdr's terminal struct, there is no JSON schema, and the event and viewer
// encodings are left out, as nothing here needs them.

use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use yukioshi_agent_screen::StatusReport;

/// Records kept per terminal. The record updated longest ago goes first when the limit is hit.
const MAX_RECORDS: usize = 256;

/// One OSC 7501 record. Words are the program's own; nothing is translated.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// idle, working, done, blocked or error.
    pub state: String,
    /// permission, question or auth (blocked only, when the program said).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub kind: Option<String>,
    /// 0..100 (working or blocked, when the program said).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub progress: Option<u8>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub app: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub msg: String,
}

impl Status {
    fn from_report(report: &StatusReport) -> Status {
        Status {
            state: report.state.into(),
            kind: report.kind.map(Into::into),
            progress: report.progress,
            app: report.app.clone(),
            title: report.title.clone(),
            msg: report.message.clone(),
        }
    }
}

/// The status records one program has reported. A hint for the terminal, not the job's state:
/// jobs keep their state from the JSON interfaces.
#[derive(Debug, Default)]
pub struct Statuses {
    root: Option<Status>,
    records: BTreeMap<String, Status>,
    turn: u64,
    since_ms: Option<u64>,
}

impl Statuses {
    /// The root record if there is one, otherwise a blocked child record.
    pub fn active(&self) -> Option<&Status> {
        self.root.as_ref().or_else(|| self.records.values().find(|s| s.state == "blocked"))
    }

    /// Counts finished turns: it goes up each time the root record leaves `working`.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// When the active state last changed, in milliseconds since the Unix epoch.
    pub fn since_ms(&self) -> Option<u64> {
        self.since_ms
    }

    /// Applies one report. A report replaces its record; `clear` removes a record and its children.
    pub fn apply(&mut self, report: &StatusReport) {
        let (was_working, was_word) = (self.working(), self.word());
        if report.state == "clear" {
            self.clear(&report.id);
        } else if report.id.is_empty() {
            self.root = Some(Status::from_report(report));
        } else {
            self.insert_child(report);
        }
        self.end_turn(was_working);
        self.stamp(was_word);
    }

    /// The program ended: its records go.
    pub fn reset(&mut self) {
        let (was_working, was_word) = (self.working(), self.word());
        self.root = None;
        self.records.clear();
        self.end_turn(was_working);
        self.stamp(was_word);
    }

    fn clear(&mut self, id: &str) {
        if id.is_empty() {
            self.root = None;
            self.records.clear();
        } else {
            let child = format!("{id}/");
            self.records.retain(|key, _| key != id && !key.starts_with(&child));
        }
    }

    fn insert_child(&mut self, report: &StatusReport) {
        if !self.records.contains_key(&report.id)
            && self.records.len() >= MAX_RECORDS - 1
            && let Some(oldest) = self.records.keys().next().cloned()
        {
            self.records.remove(&oldest);
        }
        self.records.insert(report.id.clone(), Status::from_report(report));
    }

    fn working(&self) -> bool {
        self.root.as_ref().is_some_and(|s| s.state == "working")
    }

    fn word(&self) -> Option<String> {
        self.active().map(|s| s.state.clone())
    }

    fn end_turn(&mut self, was_working: bool) {
        if was_working && !self.working() {
            self.turn += 1;
        }
    }

    fn stamp(&mut self, was_word: Option<String>) {
        if self.word() != was_word {
            self.since_ms = Some(now_ms());
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(state: &'static str, id: &str) -> StatusReport {
        StatusReport {
            state,
            kind: None,
            progress: None,
            id: id.into(),
            app: String::new(),
            title: String::new(),
            message: String::new(),
        }
    }

    #[test]
    fn a_root_report_is_the_active_status_until_cleared() {
        let mut statuses = Statuses::default();
        statuses.apply(&report("working", ""));
        assert_eq!(statuses.active().map(|s| s.state.as_str()), Some("working"));
        statuses.apply(&report("clear", ""));
        assert_eq!(statuses.active(), None);
    }

    #[test]
    fn a_blocked_child_counts_only_when_there_is_no_root() {
        let mut statuses = Statuses::default();
        statuses.apply(&report("blocked", "trust"));
        assert_eq!(statuses.active().map(|s| s.state.as_str()), Some("blocked"));
        statuses.apply(&report("working", ""));
        assert_eq!(statuses.active().map(|s| s.state.as_str()), Some("working"));
    }

    #[test]
    fn the_turn_goes_up_when_the_root_leaves_working() {
        let mut statuses = Statuses::default();
        statuses.apply(&report("working", ""));
        assert_eq!(statuses.turn(), 0);
        statuses.apply(&report("done", ""));
        assert_eq!(statuses.turn(), 1);
        statuses.apply(&report("done", ""));
        assert_eq!(statuses.turn(), 1, "a repeated report is not a new turn");
    }

    #[test]
    fn reset_removes_every_record_and_counts_a_running_turn_as_ended() {
        let mut statuses = Statuses::default();
        statuses.apply(&report("working", ""));
        statuses.apply(&report("blocked", "child"));
        statuses.reset();
        assert_eq!(statuses.active(), None);
        assert_eq!(statuses.turn(), 1);
    }

    #[test]
    fn the_record_limit_drops_the_oldest_child() {
        let mut statuses = Statuses::default();
        for n in 0..MAX_RECORDS + 10 {
            statuses.apply(&report("idle", &format!("c{n:04}")));
        }
        assert!(statuses.records.len() <= MAX_RECORDS);
        assert!(!statuses.records.contains_key("c0000"));
        assert!(statuses.records.contains_key(&format!("c{:04}", MAX_RECORDS + 9)));
    }
}
