//! Replays the 220 recorded cases of `tests/golden/load.json` (made by `tests/golden/make-load.ts` from the real
//! TypeScript layer) and compares the documents, the agent marks and the problems with what the TypeScript layer gave.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yukioshi_config::discovery::System;
use yukioshi_config::load::{self, Input, Loaded, Mark, Trust};
use yukioshi_config::paths::{self, Env};
use yukioshi_config::policy;
use yukioshi_config::trust::{self, Status};

const GOLDEN: &str = include_str!("golden/load.json");

fn golden_cases() -> Vec<Value> {
    serde_json::from_str::<Value>(GOLDEN).expect("golden json").as_array().expect("cases").clone()
}

/// Writes one recorded tree under `root`, with its link and its unreadable file.
fn materialize(root: &Path, case: &Value) {
    for dir in ["global", "home", "project", "outside"] {
        fs::create_dir_all(root.join(dir)).expect("folder");
    }
    let tree = case["tree"].as_object().expect("tree");
    for (file, text) in tree {
        let full = root.join(file);
        fs::create_dir_all(full.parent().expect("parent")).expect("folder");
        fs::write(&full, text.as_str().expect("text")).expect("write");
    }
    if let Some(link) = case["link"].as_str() {
        let full = root.join(link);
        fs::create_dir_all(full.parent().expect("parent")).expect("folder");
        let _ = fs::remove_file(&full);
        symlink(&root.join("outside").join("secret.txt"), &full);
    }
    if let Some(unreadable) = case["unreadable"].as_str() {
        make_unreadable(&root.join(unreadable));
    }
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink");
}

#[cfg(not(unix))]
fn symlink(_target: &Path, _link: &Path) {}

#[cfg(unix)]
fn make_unreadable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if path.exists() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("chmod");
    }
}

#[cfg(not(unix))]
fn make_unreadable(_path: &Path) {}

fn env_of(case: &Value) -> Env {
    case["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
        .collect()
}

/// The same placeholder the recorder writes for the root folder.
fn relative(root: &Path, text: &str) -> String {
    text.replace(root.to_string_lossy().as_ref(), "<ROOT>")
}

fn run_case(root: &Path, case: &Value) -> Loaded {
    let project = root.join("project");
    let start = root.join(case["start"].as_str().expect("start"));
    let home = root.join("home");
    let global = root.join("global");
    let state = root.join("state");
    let env = env_of(case);
    let windows = PathBuf::from("C:\\");
    if case["trusted"].as_bool() == Some(true) {
        let canonical = fs::canonicalize(&project).expect("canonical project");
        trust::grant(&canonical, &state).expect("grant");
    }
    // The recorder's location is the global project, so its trust root is the folder the session starts in.
    let trust_root = paths::real_path(&load::trust_root(&start, None));
    let decision = match trust::status(&trust_root, &state).expect("status") {
        Status::Trusted => Trust::Trusted,
        Status::Changed | Status::Untrusted => Trust::Untrusted,
    };
    load::load(&Input {
        location: &start,
        project_root: None,
        home: &home,
        global_config: &global,
        managed: System::Path(root.join("managed")),
        platform: "linux",
        windows_root: &windows,
        user: "",
        env: &env,
        trust: decision,
        global: true,
        project: true,
        claude: true,
        file: None,
        overlay: None,
        managed_preferences: None,
        managed_registry: None,
        content: case["content"].as_str(),
        wellknown: &[],
    })
}

/// What the TypeScript layer gave for one case, in the same shape the Rust output is compared in.
fn rust_view(root: &Path, loaded: &Loaded) -> Value {
    let documents: Vec<Value> = loaded
        .documents
        .iter()
        .map(|document| {
            let path = document.path.as_ref().map(|path| relative(root, &path.to_string_lossy()));
            let agents: Vec<Value> = document
                .marks
                .iter()
                .filter_map(|mark| match mark {
                    Mark::Agent(name) => Some(Value::String(name.clone())),
                    Mark::Question(_) => None,
                })
                .collect();
            json!({ "path": path, "info": Value::Object(document.info.clone()), "marked_agents": agents })
        })
        .collect();
    let problems: Vec<Value> =
        loaded.problems.iter().map(|problem| Value::String(relative(root, problem))).collect();
    let statements = policy::statements(&loaded.documents);
    let statement_view: Vec<Value> = statements
        .iter()
        .map(|item| json!({ "action": item.action, "resource": item.resource, "effect": item.effect }))
        .collect();
    json!({ "documents": documents, "problems": problems, "statements": statement_view })
}

/// The decision of each query the recorder asked, against the statements of the loaded documents.
fn decisions(loaded: &Loaded, queries: &Value) -> Value {
    let statements = policy::statements(&loaded.documents);
    let answers: Vec<Value> = queries
        .as_array()
        .into_iter()
        .flatten()
        .map(|query| {
            let action = query["action"].as_str().unwrap_or_default();
            let resource = query["resource"].as_str().unwrap_or_default();
            let effect = policy::decision(&statements, action, resource, false);
            json!({ "action": action, "resource": resource, "effect": effect })
        })
        .collect();
    Value::Array(answers)
}

fn differences(expected: &Value, actual: &Value) -> Vec<String> {
    let mut found = Vec::new();
    if expected["statements"] != actual["statements"] {
        found.push(format!("statements {} != {}", actual["statements"], expected["statements"]));
    }
    if expected["decisions"] != actual["decisions"] {
        found.push(format!("decisions {} != {}", actual["decisions"], expected["decisions"]));
    }
    let expected_docs = expected["documents"].as_array().cloned().unwrap_or_default();
    let actual_docs = actual["documents"].as_array().cloned().unwrap_or_default();
    if expected_docs.len() != actual_docs.len() {
        found.push(format!("document count {} != {}", actual_docs.len(), expected_docs.len()));
    }
    for (index, (want, got)) in expected_docs.iter().zip(&actual_docs).enumerate() {
        for field in ["path", "info", "marked_agents"] {
            if want[field] != got[field] {
                found.push(format!("document {index} {field}: {} != {}", got[field], want[field]));
            }
        }
    }
    if expected["problems"] != actual["problems"] {
        found.push(format!("problems {} != {}", actual["problems"], expected["problems"]));
    }
    found
}

#[test]
fn every_recorded_case_matches_the_typescript_layer() {
    let cases = golden_cases();
    assert_eq!(cases.len(), 220, "the golden file holds 220 cases");
    let mut mismatches = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = fs::canonicalize(base.path()).expect("real base");
        materialize(&root, case);
        let loaded = run_case(&root, case);
        let mut view = rust_view(&root, &loaded);
        view["decisions"] = decisions(&loaded, &case["expected"]["decisions"]);
        for difference in differences(&case["expected"], &view) {
            mismatches.push(format!("case {index}: {difference}"));
        }
    }
    let shown: Vec<&String> = mismatches.iter().take(12).collect();
    assert!(mismatches.is_empty(), "{} differences, first: {shown:#?}", mismatches.len());
}
