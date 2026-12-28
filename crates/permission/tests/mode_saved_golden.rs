//! Risk, mode resolution and saved approvals against the golden cases.

mod common;

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;
use yukioshi_permission::Mode;
use yukioshi_permission::mode::{self, StoredSession};
use yukioshi_permission::risk;
use yukioshi_permission::saved;

#[derive(Deserialize)]
struct RiskCase {
    action: String,
    patterns: Vec<String>,
    level: String,
}

#[derive(Deserialize)]
struct ApproveCase {
    mode: String,
    action: String,
    #[serde(rename = "lowRisk")]
    low_risk: bool,
    result: bool,
}

#[derive(Deserialize)]
struct LowRiskCase {
    action: String,
    resources: Vec<String>,
    metadata: Value,
    result: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(rename = "parentID")]
    parent_id: Option<String>,
    permission_mode: Option<String>,
}

#[derive(Deserialize)]
struct ResolveCase {
    sessions: HashMap<String, Stored>,
    session: String,
    result: String,
}

#[derive(Deserialize)]
struct ModeFile {
    risk: Vec<RiskCase>,
    approves: Vec<ApproveCase>,
    #[serde(rename = "lowRisk")]
    low_risk: Vec<LowRiskCase>,
    resolve: Vec<ResolveCase>,
}

#[derive(Deserialize)]
struct SavedCase {
    action: String,
    save: Vec<String>,
    result: Vec<String>,
}

#[derive(Deserialize)]
struct SavedFile {
    home: String,
    cases: Vec<SavedCase>,
}

#[test]
fn risk_and_modes_match_the_typescript_on_every_golden_case() {
    let file: ModeFile = common::load(include_str!("golden/mode-resolve.json"));
    let mut differences = Vec::new();
    for case in &file.risk {
        let patterns: Vec<&str> = case.patterns.iter().map(String::as_str).collect();
        let level = risk::classify(&case.action, &patterns).as_str();
        if level != case.level {
            differences.push(format!(
                "classify {:?} {:?}: {level}, TypeScript {}",
                case.action, case.patterns, case.level
            ));
        }
    }
    for case in &file.approves {
        let mode: Mode = case.mode.parse().unwrap_or(Mode::Manual);
        if mode::approves(mode, &case.action, case.low_risk) != case.result {
            differences.push(format!("approves {} {:?} {}", case.mode, case.action, case.low_risk));
        }
    }
    for case in &file.low_risk {
        let resources: Vec<&str> = case.resources.iter().map(String::as_str).collect();
        if mode::is_low_risk(&case.action, &resources, case.metadata.as_object()) != case.result {
            differences.push(format!("isLowRisk {:?} {:?}", case.action, case.resources));
        }
    }
    for case in &file.resolve {
        let sessions: HashMap<String, StoredSession> = case
            .sessions
            .iter()
            .map(|(id, stored)| {
                let session = StoredSession {
                    parent_id: stored.parent_id.clone(),
                    permission_mode: stored
                        .permission_mode
                        .as_deref()
                        .and_then(|text| text.parse().ok()),
                };
                (id.clone(), session)
            })
            .collect();
        let got = mode::resolve(|id| sessions.get(id).cloned(), &case.session);
        if got.as_str() != case.result {
            differences.push(format!(
                "resolve {} -> {}, TypeScript {}",
                case.session,
                got.as_str(),
                case.result
            ));
        }
    }
    common::assert_no_differences(
        "risk and modes",
        file.risk.len() + file.approves.len() + file.low_risk.len() + file.resolve.len(),
        &differences,
    );
}

#[test]
fn saved_approvals_match_the_typescript_on_every_golden_case() {
    let file: SavedFile = common::load(include_str!("golden/saved.json"));
    let mut differences = Vec::new();
    for case in &file.cases {
        let save: Vec<&str> = case.save.iter().map(String::as_str).collect();
        let got: Vec<&str> = saved::narrow(&case.action, &save, &file.home);
        let expected: Vec<&str> = case.result.iter().map(String::as_str).collect();
        if got != expected {
            differences.push(format!(
                "narrow {} {:?}: {got:?}, TypeScript {expected:?}",
                case.action, case.save
            ));
        }
    }
    common::assert_no_differences("saved", file.cases.len(), &differences);
    assert!(file.cases.len() >= 400);
}
