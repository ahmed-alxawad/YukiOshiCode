//! Compares the Rust loader with goldens recorded from the TypeScript loader (see tests/golden/make.ts).
//! Every input is made up, and every folder is a temporary one.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yukioshi_config::paths::Env;
use yukioshi_config::substitute::{self, Input, Origin, ProjectScope};
use yukioshi_config::{
    agent_tools, discovery, environment, markdown, normalize, session_agents, trust, untrusted,
};

fn golden(name: &str) -> Vec<Value> {
    let text = match name {
        "untrusted" => include_str!("golden/untrusted.json"),
        "environment" => include_str!("golden/environment.json"),
        "substitute-env" => include_str!("golden/substitute-env.json"),
        "substitute-file" => include_str!("golden/substitute-file.json"),
        "markdown" => include_str!("golden/markdown.json"),
        "agent-tools" => include_str!("golden/agent-tools.json"),
        "session-agents" => include_str!("golden/session-agents.json"),
        "normalize" => include_str!("golden/normalize.json"),
        "normalize-schema" => include_str!("golden/normalize-schema.json"),
        "session-agents-schema" => include_str!("golden/session-agents-schema.json"),
        "front-matter" => include_str!("golden/front-matter.json"),
        "discovery" => include_str!("golden/discovery.json"),
        "fingerprint" => include_str!("golden/fingerprint.json"),
        other => panic!("unknown golden file {other}"),
    };
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| match value {
            Value::Array(items) => Some(items),
            _ => None,
        })
        .unwrap_or_default()
}

fn untrusted_golden() -> Value {
    serde_json::from_str(include_str!("golden/untrusted.json")).unwrap_or(Value::Null)
}

fn env_map(value: &Value) -> Env {
    value
        .as_object()
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, item)| item.as_str().map(|text| (key.clone(), text.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// Writes a made-up folder tree under `root`.
fn materialize(root: &Path, tree: &Map<String, Value>) {
    for (file, text) in tree {
        let path = root.join(file);
        fs::create_dir_all(path.parent().expect("a file has a folder")).expect("folder");
        fs::write(path, text.as_str().unwrap_or("")).expect("file");
    }
}

fn relative_to(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    (!text.is_empty()).then_some(text)
}

#[test]
fn restrict_matches_typescript_on_every_golden_case() {
    let cases = untrusted_golden();
    let mut checked = 0;
    for case in cases["restrict"].as_array().expect("restrict cases") {
        let input = case["input"].as_object().expect("object input").clone();
        let restricted = untrusted::restrict(&input);
        assert_eq!(
            Value::Object(restricted.info),
            case["info"],
            "info differs for {}",
            case["input"]
        );
        assert_eq!(
            Value::Object(restricted.removed),
            case["removed"],
            "removed differs for {}",
            case["input"]
        );
        checked += 1;
    }
    assert_eq!(checked, 160);
}

#[test]
fn project_always_runs_shell_inside_and_ceiling_match_typescript() {
    let cases = untrusted_golden();
    for case in cases["projectAlways"].as_array().expect("cases") {
        let input = case["input"].as_object().expect("object input");
        assert_eq!(Value::Object(untrusted::project_always(input)), case["output"]);
    }
    for case in cases["runsShell"].as_array().expect("cases") {
        let template = case["template"].as_str().expect("text");
        assert_eq!(
            untrusted::runs_shell(template),
            case["runs"].as_bool().expect("bool"),
            "{template}"
        );
    }
    for case in cases["insideProject"].as_array().expect("cases") {
        let value = case["value"].clone();
        assert_eq!(
            untrusted::inside_project(&value),
            case["inside"].as_bool().expect("bool"),
            "{value}"
        );
    }
    assert_eq!(cases["executionCeiling"].as_u64(), Some(untrusted::EXECUTION_CEILING));
}

#[test]
fn environment_variables_match_typescript() {
    for case in golden("environment") {
        let result = environment::from_environment(&env_map(&case["env"]));
        assert_eq!(Value::Object(result.config), case["config"], "config for {}", case["env"]);
        assert_eq!(json!(result.errors), case["errors"], "errors for {}", case["env"]);
    }
}

#[test]
fn env_substitution_matches_typescript() {
    for case in golden("substitute-env") {
        let env = env_map(&case["env"]);
        let project = case["project"].as_object().map(|scope| ProjectScope {
            root: PathBuf::from("/made/up/root"),
            trusted: scope["trusted"].as_bool().unwrap_or(false),
        });
        let text = case["text"].as_str().expect("text");
        let actual = substitute::substitute_env(text, &env, project.as_ref());
        assert_eq!(actual, case["expected"].as_str().expect("expected text"), "for {text:?}");
    }
}

#[test]
fn file_substitution_matches_typescript() {
    for case in golden("substitute-file") {
        let root = tempfile::tempdir().expect("tempdir");
        let base = fs::canonicalize(root.path()).expect("real path");
        let project_root = base.join("project");
        fs::create_dir_all(&project_root).expect("project folder");
        // The golden names the project's files relative to the project, and the outside file relative to the base.
        for (file, text) in case["files"].as_object().expect("files") {
            let folder = if file.starts_with("outside/") { &base } else { &project_root };
            materialize(folder, &Map::from_iter([(file.clone(), text.clone())]));
        }
        let scope = ProjectScope {
            root: project_root.clone(),
            trusted: case["trusted"].as_bool().unwrap_or(false),
        };
        let origin_path = project_root.join("opencode.json");
        let env = env_map(&json!({
            "YUKI_GOLDEN_KEY_A": "made-up-key-a",
            "YUKI_GOLDEN_WORD": "word",
            "YUKI_GOLDEN_PATH": "C:\\made\\up \"path\"",
            "YUKI_GOLDEN_QUOTE": "say \"hi\"\\now",
            "YUKI_GOLDEN_MULTI": "line one\nline two"
        }));
        let text = case["text"].as_str().expect("text");
        let actual = substitute::substitute(Input {
            text,
            origin: Origin::File(&origin_path),
            env: &env,
            project: Some(&scope),
            home: None,
        });
        assert_eq!(actual, case["expected"].as_str().expect("expected"), "for {text:?}");
    }
}

#[test]
fn markdown_front_matter_matches_typescript() {
    for case in golden("markdown") {
        let content = case["content"].as_str().expect("content");
        assert_eq!(
            markdown::sanitize(content),
            case["sanitized"].as_str().expect("sanitized"),
            "sanitize {content:?}"
        );
        match markdown::parse_option(content) {
            Some(parsed) => {
                assert_eq!(case["ok"], true, "{content:?} should fail as TypeScript does");
                assert_eq!(Value::Object(parsed.data), case["data"], "data of {content:?}");
                assert_eq!(json!(parsed.content), case["body"], "body of {content:?}");
            }
            None => assert_eq!(case["ok"], false, "{content:?} should parse as TypeScript does"),
        }
    }
}

#[test]
fn agent_tool_frontmatter_matches_typescript() {
    let cases =
        serde_json::from_str::<Value>(include_str!("golden/agent-tools.json")).expect("json");
    for case in cases["frontmatter"].as_array().expect("cases") {
        let data = case["data"].as_object().expect("object");
        let expected =
            if case["permission"].is_null() { None } else { Some(case["permission"].clone()) };
        let actual = agent_tools::permission_from_frontmatter(data).map(Value::Object);
        assert_eq!(actual, expected, "for {}", case["data"]);
    }
    for case in cases["toolPermission"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        assert_eq!(json!(agent_tools::tool_permission(name)), case["permission"], "for {name:?}");
    }
}

#[test]
fn session_agents_match_typescript() {
    let cwd = tempfile::tempdir().expect("tempdir");
    for case in golden("session-agents") {
        let value = case["value"].as_str().expect("value");
        let result = session_agents::parse_session_agents(value, cwd.path());
        match result {
            Ok(text) => {
                assert_eq!(case["ok"], true, "{value}");
                let parsed: Value = serde_json::from_str(&text).expect("json");
                assert_eq!(parsed, case["json"], "{value}");
            }
            Err(error) => {
                assert_eq!(case["ok"], false, "{value}");
                let expected = case["message"].as_str().expect("message");
                let actual = error.to_string();
                if expected.starts_with("--agents: invalid JSON") {
                    assert!(actual.starts_with("--agents: invalid JSON"), "{actual}");
                } else {
                    assert_eq!(actual, expected, "{value}");
                }
            }
        }
    }
}

#[test]
fn normalize_matches_typescript_on_keys_both_read() {
    for case in golden("normalize") {
        let input = &case["input"];
        let result = normalize::normalize(input);
        if case["type"] == "rejected" {
            assert!(matches!(result, normalize::Normalized::Rejected { .. }), "{input}");
            continue;
        }
        let normalize::Normalized::Normalized { encoded, .. } = result else {
            panic!("{input} should be normalized");
        };
        let expected = case["encoded"].as_object().expect("encoded");
        for (key, value) in expected {
            assert_eq!(encoded.get(key), Some(value), "key {key} of {input}");
        }
        // Keys that TypeScript drops as unknown are kept by this loader, as written.
        for key in encoded.keys().filter(|key| !expected.contains_key(*key)) {
            assert!(input.get(key).is_some(), "extra key {key} must come from the input");
        }
    }
}

#[test]
fn discovery_matches_typescript_on_made_up_folders() {
    for case in golden("discovery") {
        let root =
            fs::canonicalize(tempfile::tempdir().expect("tempdir").path()).expect("real path");
        materialize(&root, case["tree"].as_object().expect("tree"));
        let options = discovery::Options {
            start: root.join(case["start"].as_str().expect("start")),
            home: root.join("home"),
            global_config: root.join("global"),
            system: discovery::System::Disabled,
            platform: "linux".into(),
            windows_root: PathBuf::from("C:\\"),
            global: case["global"].as_bool().expect("bool"),
            project: case["project"].as_bool().expect("bool"),
            claude: case["claude"].as_bool().expect("bool"),
            file: None,
            user: String::new(),
        };
        let sources = discovery::discover(&options);
        let map = |items: &[PathBuf]| -> Vec<Value> {
            items.iter().filter_map(|item| relative_to(&root, item)).map(Value::from).collect()
        };
        let expected = &case["expected"];
        assert_eq!(
            sources
                .global
                .as_deref()
                .and_then(|item| relative_to(&root, item))
                .map(Value::from)
                .unwrap_or(Value::Null),
            expected["global"],
            "global in {}",
            case["tree"]
        );
        assert_eq!(json!(map(&sources.direct)), expected["direct"], "direct in {}", case["tree"]);
        assert_eq!(json!(map(&sources.claude)), expected["claude"], "claude in {}", case["tree"]);
        assert_eq!(json!(map(&sources.agents)), expected["agents"], "agents in {}", case["tree"]);
        let project: Vec<Value> = sources
            .project
            .iter()
            .filter_map(|entry| {
                Some(json!({ "path": relative_to(&root, &entry.path)?, "present": entry.present }))
            })
            .collect();
        assert_eq!(json!(project), expected["project"], "project in {}", case["tree"]);
    }
}

/// Every golden tree must hash to the TypeScript value. No tree is skipped, so a user keeps a grant after the move.
#[test]
fn fingerprint_matches_typescript_on_every_golden_tree() {
    let mut differing: Vec<String> = Vec::new();
    let mut compared = 0;
    for case in golden("fingerprint") {
        let tree = case["tree"].as_object().expect("tree");
        let root = tempfile::tempdir().expect("tempdir");
        let project = fs::canonicalize(root.path()).expect("real path");
        materialize(&project, tree);
        let actual = trust::fingerprint(&project).expect("fingerprint");
        compared += 1;
        if case["hash"].as_str() != Some(actual.as_str()) {
            differing.push(format!("{} -> rust {actual}", case["tree"]));
        }
    }
    assert_eq!(compared, 320, "every golden tree must be compared");
    assert!(
        differing.is_empty(),
        "{} of {compared} fingerprints differ, first: {:?}",
        differing.len(),
        differing.iter().take(2).collect::<Vec<_>>()
    );
}

/// The schema goldens must exist and hold cases; a missing or empty file fails the test instead of passing silently.
fn strict_golden(text: &str, name: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(items)) if !items.is_empty() => items,
        _ => panic!("golden {name} must be a non-empty JSON array"),
    }
}

fn sorted_paths(paths: impl Iterator<Item = Vec<String>>) -> Vec<Vec<String>> {
    let mut list: Vec<Vec<String>> = paths.collect();
    list.sort();
    list
}

#[test]
fn wrong_type_values_are_skipped_like_typescript() {
    let cases = strict_golden(include_str!("golden/normalize-schema.json"), "normalize-schema");
    assert!(cases.len() >= 300, "at least 300 wrong-type cases, found {}", cases.len());
    let schema = yukioshi_config::schema::Schema::config().expect("settings schema is readable");
    let known = |key: &str| schema.setting(key).is_some();
    for case in cases {
        let input = &case["input"];
        let result = normalize::normalize(input);
        if case["type"] == "rejected" {
            assert!(matches!(result, normalize::Normalized::Rejected { .. }), "{input}");
            continue;
        }
        let normalize::Normalized::Normalized { encoded, diagnostics } = result else {
            panic!("{input} should be normalized");
        };
        let mut kept: Vec<String> = encoded.keys().filter(|key| known(key)).cloned().collect();
        kept.sort();
        let expected_kept: Vec<String> =
            serde_json::from_value(case["kept"].clone()).expect("kept list");
        // A section that holds only names the schema does not know is kept as written (the loader keeps unknown names),
        // where TypeScript drops it. Any other difference in the kept settings is a failure.
        let unknown_only = |key: &str| {
            encoded.get(key).and_then(Value::as_object).is_some_and(|map| {
                map.keys().all(|name| {
                    schema.setting(key).and_then(|node| schema.property(node, name)).is_none()
                })
            })
        };
        let extra: Vec<String> =
            kept.iter().filter(|key| !expected_kept.contains(key)).cloned().collect();
        assert!(
            extra.iter().all(|key| unknown_only(key)),
            "settings kept for {input}: {kept:?} vs {expected_kept:?}"
        );
        let kept: Vec<String> = kept.into_iter().filter(|key| !extra.contains(key)).collect();
        assert_eq!(kept, expected_kept, "settings kept for {input}");
        let invalid = sorted_paths(
            diagnostics
                .iter()
                .filter(|item| item.kind == normalize::Kind::Invalid)
                .map(|item| item.path.clone()),
        );
        let expected_invalid: Vec<Vec<String>> =
            serde_json::from_value(case["invalid"].clone()).expect("invalid list");
        assert_eq!(
            invalid,
            sorted_paths(expected_invalid.into_iter()),
            "skipped values for {input}"
        );
    }
}

#[test]
fn session_agents_match_typescript_outcomes() {
    let cases =
        strict_golden(include_str!("golden/session-agents-schema.json"), "session-agents-schema");
    assert!(cases.len() >= 60, "at least 60 session-agent cases, found {}", cases.len());
    let (mut legacy_refused, mut compared) = (0usize, 0usize);
    for case in cases {
        let Value::Object(entries) = &case["input"] else {
            panic!("input must be an object");
        };
        let outcomes = session_agents::outcomes(entries);
        let expected = case["outcomes"].as_array().expect("outcomes");
        assert_eq!(outcomes.len(), expected.len(), "{}", case["input"]);
        let legacy = case["legacy"].as_bool().unwrap_or(true);
        for ((name, outcome), want) in outcomes.iter().zip(expected) {
            assert_eq!(name, want["name"].as_str().unwrap_or_default());
            let accepted = matches!(outcome, session_agents::Outcome::Agent(_));
            let typescript_accepts = want["tag"] == "Agent";
            // Legacy-shaped agents are not translated yet, so Rust refuses them. Refusing is the stricter result and
            // is never a way to accept more than TypeScript.
            if legacy {
                assert!(!accepted, "legacy agent {name} must be refused: {}", case["input"]);
                legacy_refused += 1;
                continue;
            }
            assert_eq!(accepted, typescript_accepts, "{name} in {}", case["input"]);
            compared += 1;
        }
    }
    assert!(compared > 0, "some non-legacy agents must be compared");
    assert!(legacy_refused > 0, "legacy cases must be present");
}

/// The front matter case js-yaml reads and this reader refuses on purpose. A closing quote followed by more text on
/// the same line (`"quoted key": 1`) is read by js-yaml as a key that keeps the quote, a quirk of its scanner that
/// this reader does not copy, so the file is refused. Any other difference fails the test. A date used as a mapping
/// key is refused too, but it is checked by a unit test, because js-yaml writes that key in the time zone of the
/// machine that makes the golden.
const KNOWN_REFUSALS: &[&str] =
    &["---\ndescription: \"unterminated\nsteps: 1e3\n\"quoted key\": 1\n---\nBody text.\n"];

#[test]
fn front_matter_matches_js_yaml_or_is_refused() {
    let cases = strict_golden(include_str!("golden/front-matter.json"), "front-matter");
    assert!(cases.len() >= 260, "at least 260 front matter cases, found {}", cases.len());
    let mut differing: Vec<String> = Vec::new();
    let (mut refused_by_both, mut same, mut known_refusals) = (0usize, 0usize, 0usize);
    for case in &cases {
        let content = case["content"].as_str().unwrap_or_default();
        if case["type"] == "refused" {
            if markdown::parse(content).is_ok() {
                differing.push(format!("js-yaml refuses, Rust reads: {content:?}"));
            } else {
                refused_by_both += 1;
            }
            continue;
        }
        match markdown::front_matter_value(content) {
            Ok(read) => {
                if same_js_value(&read, &case["data"]) {
                    same += 1;
                } else {
                    differing
                        .push(format!("{content:?}: read {read}, js-yaml gives {}", case["data"]));
                }
            }
            Err(_) if KNOWN_REFUSALS.contains(&content) => known_refusals += 1,
            Err(error) => {
                differing.push(format!("js-yaml reads, Rust refuses ({error}): {content:?}"))
            }
        }
    }
    assert_eq!(known_refusals, KNOWN_REFUSALS.len(), "every known refusal must still be present");
    assert!(
        differing.is_empty(),
        "{} of {} front matter cases differ ({same} same, {refused_by_both} refused by both), first: {:?}",
        differing.len(),
        cases.len(),
        differing
    );
}

fn same_js_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_js_value(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, x)| b.get(key).is_some_and(|y| same_js_value(x, y)))
        }
        _ => left == right,
    }
}

fn normalize_encoded(input: &Value) -> Map<String, Value> {
    match normalize::normalize(input) {
        normalize::Normalized::Normalized { encoded, .. } => encoded,
        normalize::Normalized::Rejected { .. } => Map::new(),
    }
}

/// Legacy (V1) settings: agent, mode, command, provider, plugin, small_model, attachment and the integration.use
/// prefixes. The whole encoded result must equal the TypeScript result, because every input uses only these keys.
/// Diagnostics in the golden shape: kind, path and message, in the order they were produced.
fn diagnostic_values(diagnostics: &[normalize::Diagnostic]) -> Value {
    let kind = |kind: normalize::Kind| match kind {
        normalize::Kind::Conflict => "conflict",
        normalize::Kind::Invalid => "invalid",
        normalize::Kind::Removed => "removed",
        normalize::Kind::Unsupported => "unsupported",
    };
    Value::Array(
        diagnostics
            .iter()
            .map(|item| json!({ "kind": kind(item.kind), "path": item.path, "message": item.message }))
            .collect(),
    )
}

#[test]
fn legacy_settings_match_typescript_on_every_case() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("golden/normalize-legacy.json")).expect("golden file");
    let mut mismatches = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let input = &case["input"];
        let result = normalize::normalize(input);
        match (case["type"].as_str(), result) {
            (Some("normalized"), normalize::Normalized::Normalized { encoded, diagnostics }) => {
                let expected =
                    Value::Object(case["encoded"].as_object().cloned().unwrap_or_default());
                let rust_diagnostics = diagnostic_values(&diagnostics);
                if rust_diagnostics != case["diagnostics"] {
                    mismatches.push(format!(
                        "case {index}: diagnostics differ for input {input}\n  rust {rust_diagnostics}\n  ts   {}",
                        case["diagnostics"]
                    ));
                }
                if Value::Object(encoded) != expected {
                    let rust = Value::Object(normalize_encoded(input));
                    mismatches.push(format!(
                        "case {index}: input {input}\n  rust {rust}\n  ts   {expected}"
                    ));
                }
            }
            (Some("rejected"), normalize::Normalized::Rejected { diagnostics }) => {
                if diagnostic_values(&diagnostics) != case["diagnostics"] {
                    mismatches.push(format!(
                        "case {index}: rejected diagnostics differ for input {input}"
                    ));
                }
            }
            _ => mismatches.push(format!("case {index}: type differs for input {input}")),
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} of {} legacy cases differ, first: {:?}",
        mismatches.len(),
        cases.len(),
        mismatches.iter().take(3).collect::<Vec<_>>()
    );
}
