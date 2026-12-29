//! Ported from packages/core/test/config/session-agents.test.ts: `--agents` values.

use std::fs;

use serde_json::json;
use yukioshi_config::session_agents::{MAX_BYTES, parse_session_agents};

#[test]
fn accepts_an_inline_json_object_and_returns_the_checked_json() {
    let text = parse_session_agents(
        r#"{"scout":{"prompt":"Find the file.","description":"Finds files"}}"#,
        std::path::Path::new("/"),
    )
    .expect("ok");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("json"),
        json!({ "scout": { "prompt": "Find the file.", "description": "Finds files" } })
    );
}

#[test]
fn reads_a_json_file_given_as_a_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("agents.json"), r#"{"reviewer":{"prompt":"Review the diff."}}"#)
        .expect("write");
    let text = parse_session_agents("agents.json", dir.path()).expect("ok");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("json"),
        json!({ "reviewer": { "prompt": "Review the diff." } })
    );
}

#[test]
fn refuses_an_agent_without_a_prompt_with_the_reason() {
    let error =
        parse_session_agents(r#"{"bad":{"description":"no prompt"}}"#, std::path::Path::new("/"))
            .expect_err("refused");
    assert_eq!(
        error.to_string(),
        r#"--agents: agent "bad" is not valid: needs a non-empty "prompt" (the system prompt)"#
    );
}

#[test]
fn refuses_invalid_json_and_a_missing_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let invalid = parse_session_agents(r#"{"a":"#, dir.path()).expect_err("refused");
    assert!(invalid.to_string().starts_with("--agents: invalid JSON"));
    let missing = parse_session_agents("missing.json", dir.path()).expect_err("refused");
    assert!(missing.to_string().contains("is neither a JSON object nor a readable file"));
}

#[test]
fn refuses_a_value_over_64_kb() {
    let big = json!({ "a": { "prompt": "x".repeat(MAX_BYTES) } }).to_string();
    let error = parse_session_agents(&big, std::path::Path::new("/")).expect_err("refused");
    assert!(error.to_string().contains("larger than 64 KB"));
}

#[test]
fn refuses_an_entry_that_is_not_an_object_and_a_non_object_document() {
    let entry =
        parse_session_agents(r#"{"n": 5}"#, std::path::Path::new("/")).expect_err("refused");
    assert_eq!(entry.to_string(), r#"--agents: agent "n" is not valid: must be an object"#);
    // Only text that starts with `{` is read as inline JSON; an array must come from a file.
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("list.json"), "[1,2]").expect("write");
    let document = parse_session_agents("list.json", dir.path()).expect_err("refused");
    assert_eq!(
        document.to_string(),
        "--agents: expected a JSON object mapping agent names to definitions"
    );
}
