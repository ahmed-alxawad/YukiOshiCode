//! Compares the configuration parser with golden/config.json, made by golden/make.ts from the TypeScript schema.
//! Numbers are compared as numbers, so 1 and 1.0 are the same value.

use serde_json::Value;
use yukioshi_search::config::{IndexingConfig, OpenResult, open_options};

fn as_numbers(value: Value) -> Value {
    match value {
        Value::Number(number) => Value::from(number.as_f64().unwrap_or(f64::NAN)),
        Value::Array(items) => Value::Array(items.into_iter().map(as_numbers).collect()),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, as_numbers(v))).collect())
        }
        other => other,
    }
}

#[test]
fn golden_configs_match_the_typescript_schema() {
    let golden: Value =
        serde_json::from_str(include_str!("golden/config.json")).expect("golden file");
    let cases = golden["cases"].as_array().expect("cases");
    let mut failures = Vec::new();
    for case in cases {
        let input = case["input"].clone();
        let parsed: Result<IndexingConfig, _> = serde_json::from_value(input.clone());
        let expected_parsed = case["parsed"].as_bool().unwrap_or(false);
        if parsed.is_ok() != expected_parsed {
            failures.push(format!("parse differs for {input}"));
            continue;
        }
        let Ok(config) = parsed else { continue };
        let got = match open_options(&config) {
            OpenResult::Configured(options) => {
                let mut value = serde_json::to_value(*options).expect("serialise");
                value = as_numbers(value);
                serde_json::json!({ "configured": true, "options": value })
            }
            OpenResult::NotConfigured { reason } => {
                serde_json::json!({ "configured": false, "reason": reason })
            }
        };
        let want = as_numbers(case["result"].clone());
        if got != want {
            failures.push(format!("options differ for {input}: got {got} want {want}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
