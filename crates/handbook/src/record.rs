//! One handbook entry, and the checks every entry must pass before it is served.

use serde::{Deserialize, Serialize};

/// Agent id, and the program name a command must start with.
pub const AGENTS: [(&str, &str); 4] = [
    ("claude-code", "claude"),
    ("codex", "codex"),
    ("antigravity", "agy"),
    ("opencode", "opencode"),
];

pub const SYSTEMS: [&str; 3] = ["linux", "macos", "windows"];

/// The fixed tasks a question can be about. A record belongs to one of them, or to none.
pub const TASKS: [&str; 15] = [
    "start",
    "continue",
    "stop",
    "permissions",
    "model",
    "output",
    "subagents",
    "background",
    "mcp",
    "settings",
    "instructions",
    "usage",
    "signin",
    "sandbox",
    "exit",
];

/// Commands that are not a program name but still start a line of the handbook.
const COMMAND_PREFIXES: [&str; 7] = ["/", "POST ", "GET ", "Ctrl+", "Shift+", "Alt+", "Esc"];

pub const MAX_ID: usize = 48;
pub const MAX_VERSION: usize = 24;
pub const MAX_PURPOSE: usize = 120;
pub const MAX_COMMAND: usize = 200;
pub const MAX_EXPLAIN: usize = 300;
pub const MAX_SYSTEM: usize = 160;
pub const MAX_SOURCE: usize = 120;
pub const MAX_TRAP: usize = 300;
pub const MAX_WARNING: usize = 300;
pub const MAX_KEYWORDS: usize = 10;
pub const MAX_KEYWORD: usize = 24;
pub const MIN_ASKS: usize = 4;
pub const MAX_ASKS: usize = 8;
pub const MAX_ASK: usize = 80;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub agent: String,
    /// The task this record answers, one of `TASKS`; empty when it fits none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task: String,
    pub purpose: String,
    pub command: String,
    pub explain: String,
    pub linux: String,
    pub macos: String,
    pub windows: String,
    pub version: String,
    pub source: String,
    /// True when the syntax was run or read in the program's own help or source.
    pub confirmed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trap: String,
    /// Ways a beginner would ask for this record, in their own words.
    #[serde(default)]
    pub asks: Vec<String>,
    /// Systems where the command does not work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_on: Vec<String>,
    /// False for records that switch off a sandbox or every permission check.
    /// Such records are never returned by a search; they are read by id only.
    #[serde(default = "offered", skip_serializing_if = "is_offered")]
    pub offer: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub warning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub safe_way: String,
}

fn offered() -> bool {
    true
}

/// The default of `offer`: a record that is offered is written without the field.
fn is_offered(offer: &bool) -> bool {
    *offer
}

impl Record {
    /// The note for one system, as written in the record.
    pub fn note(&self, system: &str) -> &str {
        match system {
            "linux" => &self.linux,
            "macos" => &self.macos,
            _ => &self.windows,
        }
    }

    /// The program name this record's agent runs.
    pub fn binary(&self) -> Option<&'static str> {
        AGENTS.iter().find(|(id, _)| *id == self.agent).map(|(_, bin)| *bin)
    }

    /// Every problem with this entry, each with the id and the field it concerns.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let id = &self.id;
        if id.is_empty()
            || id.len() > MAX_ID
            || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            out.push(format!(
                "{id}: id must be lower-case words joined by '-', at most {MAX_ID} characters"
            ));
        }
        if self.binary().is_none() {
            out.push(format!("{id}: unknown agent '{}'", self.agent));
        }
        if !self.task.is_empty() && !TASKS.contains(&self.task.as_str()) {
            out.push(format!("{id}: unknown task '{}'", self.task));
        }
        self.check_command(&mut out);
        check_text(&mut out, id, "purpose", &self.purpose, MAX_PURPOSE);
        check_text(&mut out, id, "explain", &self.explain, MAX_EXPLAIN);
        check_text(&mut out, id, "version", &self.version, MAX_VERSION);
        check_text(&mut out, id, "source", &self.source, MAX_SOURCE);
        check_text(&mut out, id, "linux", &self.linux, MAX_SYSTEM);
        check_text(&mut out, id, "macos", &self.macos, MAX_SYSTEM);
        check_text(&mut out, id, "windows", &self.windows, MAX_SYSTEM);
        check_optional(&mut out, id, "trap", &self.trap, MAX_TRAP);
        self.check_keywords(&mut out);
        self.check_asks(&mut out);
        if let Some(bad) = self.not_on.iter().find(|s| !SYSTEMS.contains(&s.as_str())) {
            out.push(format!("{id}: not_on has unknown system '{bad}'"));
        }
        if !self.offer {
            check_text(&mut out, id, "warning", &self.warning, MAX_WARNING);
            check_text(&mut out, id, "safe_way", &self.safe_way, MAX_WARNING);
        }
        out
    }

    fn check_command(&self, out: &mut Vec<String>) {
        let id = &self.id;
        if self.command.trim().is_empty() || self.command.chars().count() > MAX_COMMAND {
            out.push(format!("{id}: command is empty or longer than {MAX_COMMAND} characters"));
            return;
        }
        let Some(binary) = self.binary() else { return };
        let first = self.command.split_whitespace().next().unwrap_or("");
        let is_prefixed = COMMAND_PREFIXES.iter().any(|p| self.command.starts_with(p));
        if first != binary && !is_prefixed {
            out.push(format!("{id}: command must start with '{binary}' (agent {})", self.agent));
        }
    }

    fn check_asks(&self, out: &mut Vec<String>) {
        let id = &self.id;
        if !(MIN_ASKS..=MAX_ASKS).contains(&self.asks.len()) {
            out.push(format!("{id}: needs {MIN_ASKS} to {MAX_ASKS} asks, has {}", self.asks.len()));
        }
        for ask in &self.asks {
            check_text(out, id, "asks", ask, MAX_ASK);
        }
    }

    fn check_keywords(&self, out: &mut Vec<String>) {
        let id = &self.id;
        if self.keywords.len() > MAX_KEYWORDS {
            out.push(format!("{id}: at most {MAX_KEYWORDS} keywords"));
        }
        for word in &self.keywords {
            let plain = !word.is_empty()
                && word.len() <= MAX_KEYWORD
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c));
            if !plain {
                out.push(format!("{id}: keyword '{word}' must be lower-case, without spaces"));
            }
        }
    }
}

fn check_text(out: &mut Vec<String>, id: &str, field: &str, value: &str, max: usize) {
    if value.trim().is_empty() {
        out.push(format!("{id}: required field '{field}' is empty"));
    } else {
        check_optional(out, id, field, value, max);
    }
}

fn check_optional(out: &mut Vec<String>, id: &str, field: &str, value: &str, max: usize) {
    if value.chars().count() > max {
        out.push(format!("{id}: field '{field}' is longer than {max} characters"));
    }
}
