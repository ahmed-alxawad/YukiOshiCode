//! The agent handbook: short, checked records of the commands that control
//! Claude Code, Codex, Antigravity and OpenCode, searchable without a model or network.
//!
//! The records are JSON files in `records/`, one per agent, built into the program.
//! Every record is checked by `validate`, which the tests and the start of the backend use.

mod record;
mod search;
mod task;
mod text;

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde::Deserialize;

pub use record::{AGENTS, Record, SYSTEMS, TASKS};
pub use search::{Answer, SearchParams};

/// Input of the `handbook.get` call.
#[derive(Debug, Clone, Deserialize)]
pub struct GetParams {
    pub id: String,
}

/// The bundled records, one file per agent: (agent id, JSON text).
pub const FILES: [(&str, &str); 4] = [
    ("claude-code", include_str!("../records/claude-code.json")),
    ("codex", include_str!("../records/codex.json")),
    ("antigravity", include_str!("../records/antigravity.json")),
    ("opencode", include_str!("../records/opencode.json")),
];

static HANDBOOK: OnceLock<Result<search::Index, String>> = OnceLock::new();

/// Parses and checks the given files. Every problem found is returned, not only the first.
pub fn validate(files: &[(&str, &str)]) -> Result<Vec<Record>, Vec<String>> {
    let mut problems = Vec::new();
    let mut records = Vec::new();
    let mut ids = BTreeSet::new();
    for (agent, text) in files {
        let parsed: Vec<Record> = match serde_json::from_str(text) {
            Ok(parsed) => parsed,
            Err(error) => {
                problems.push(format!("{agent}.json: {error}"));
                continue;
            }
        };
        for record in parsed {
            if record.agent != *agent {
                problems.push(format!(
                    "{}: listed in {agent}.json but agent is '{}'",
                    record.id, record.agent
                ));
            }
            if !ids.insert(record.id.clone()) {
                problems.push(format!("{}: duplicate id", record.id));
            }
            problems.extend(record.problems());
            records.push(record);
        }
    }
    if problems.is_empty() { Ok(records) } else { Err(problems) }
}

fn handbook() -> Result<&'static search::Index, String> {
    HANDBOOK
        .get_or_init(|| match validate(&FILES) {
            Ok(records) => Ok(search::Index::new(records)),
            Err(problems) => Err(problems.join("; ")),
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Finds the records that best match the words of a question.
pub fn search(params: &SearchParams) -> Result<Answer, String> {
    handbook()?.search(params)
}

/// The whole record with this id, including records that are never offered by search.
pub fn get(id: &str) -> Result<Option<&'static Record>, String> {
    Ok(handbook()?.get(id))
}

/// Every record, in file order. For the tests and for listing.
pub fn all() -> Result<&'static [Record], String> {
    Ok(handbook()?.records())
}
