//! Ported from packages/core/test/config/environment.test.ts: the documented variables.

use serde_json::json;
use yukioshi_config::environment::{Result, from_environment};
use yukioshi_config::paths::Env;

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs.iter().map(|(name, value)| ((*name).to_string(), (*value).to_string())).collect()
}

fn config_of(pairs: &[(&str, &str)]) -> serde_json::Value {
    serde_json::Value::Object(from_environment(&env(pairs)).config)
}

#[test]
fn off_and_empty_values_change_nothing() {
    assert_eq!(from_environment(&env(&[("YUKIOSHI_DISABLE_SHARE", "0")])), Result::default());
    assert_eq!(from_environment(&env(&[("YUKIOSHI_DISABLE_SHARE", "")])), Result::default());
}

#[test]
fn switches_map_to_the_setting_they_name() {
    let result = from_environment(&env(&[
        ("YUKIOSHI_DISABLE_SHARE", "1"),
        ("YUKIOSHI_DISABLE_AUTOCOMPACT", "true"),
        ("YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS", "1"),
        ("YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS", "1"),
    ]));
    assert!(result.errors.is_empty());
    assert_eq!(
        serde_json::Value::Object(result.config),
        json!({ "share": "disabled", "compaction": { "auto": false }, "subagents": { "parallel": true, "background": true } })
    );
}

#[test]
fn web_search_stays_off_until_a_provider_is_named_or_switched_on() {
    assert_eq!(config_of(&[]), json!({}));
    assert_eq!(
        config_of(&[("YUKIOSHI_ENABLE_EXA", "1")]),
        json!({ "websearch": { "provider": "exa" } })
    );
    assert_eq!(
        config_of(&[("YUKIOSHI_EXPERIMENTAL_PARALLEL", "1")]),
        json!({ "websearch": { "provider": "parallel" } })
    );
    assert_eq!(
        config_of(&[("YUKIOSHI_ENABLE_EXA", "1"), ("YUKIOSHI_WEBSEARCH_PROVIDER", "tavily")]),
        json!({ "websearch": { "provider": "tavily" } })
    );
    assert_eq!(config_of(&[("YUKIOSHI_WEBSEARCH_PROVIDER", "unknown")]), json!({}));
}

#[test]
fn yukioshi_permission_is_merged_as_the_permission_object() {
    assert_eq!(
        config_of(&[("YUKIOSHI_PERMISSION", r#"{"bash":{"*":"ask"}}"#)]),
        json!({ "permission": { "bash": { "*": "ask" } } })
    );
}

#[test]
fn a_malformed_yukioshi_permission_is_reported_without_its_value() {
    let result = from_environment(&env(&[("YUKIOSHI_PERMISSION", r#"{"secret-token": "#)]));
    assert!(result.config.is_empty());
    assert_eq!(result.errors.len(), 1);
    assert!(!result.errors.join("\n").contains("secret-token"));
}

#[test]
fn a_permission_that_is_not_an_object_is_reported() {
    let result = from_environment(&env(&[("YUKIOSHI_PERMISSION", "[1]")]));
    assert_eq!(
        result.errors,
        vec!["YUKIOSHI_PERMISSION must be a JSON object; it was ignored".to_string()]
    );
}

#[test]
fn the_switch_names_accept_spaces_and_any_case() {
    assert_eq!(config_of(&[("YUKIOSHI_DISABLE_SHARE", " TRUE ")]), json!({ "share": "disabled" }));
    assert_eq!(config_of(&[("YUKIOSHI_DISABLE_SHARE", "yes")]), json!({}));
}
