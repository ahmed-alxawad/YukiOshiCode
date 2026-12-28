//! Every golden example is read as its named Rust type, written again and compared with the input.

use std::collections::BTreeMap;

use serde_json::Value;
use yukioshi_api::generated::roundtrip_as;

const EXAMPLES: &str = include_str!("golden/examples.json");
const OPENAPI: &str = include_str!("../../../packages/protocol/openapi.json");

#[derive(serde::Deserialize)]
struct Example {
    schema: String,
    rust: String,
    kind: String,
    value: Value,
}

fn examples() -> Vec<Example> {
    serde_json::from_str(EXAMPLES).expect("examples.json parses")
}

fn kind_group(kind: &str) -> &str {
    if kind.starts_with("variant-") { "variant" } else { kind }
}

#[test]
fn every_example_round_trips_through_its_type() {
    let examples = examples();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for example in &examples {
        *counts.entry(kind_group(&example.kind)).or_default() += 1;
        match roundtrip_as(&example.rust, &example.value) {
            Ok(output) if output == example.value => {}
            Ok(output) => failures.push(format!(
                "{} {} ({}): output differs\n  in:  {}\n  out: {}",
                example.schema, example.kind, example.rust, example.value, output
            )),
            Err(error) => failures
                .push(format!("{} {} ({}): {error}", example.schema, example.kind, example.rust)),
        }
    }
    eprintln!("round trip: {} examples, by kind {counts:?}", examples.len());
    assert!(
        failures.is_empty(),
        "{} of {} examples failed:\n{}",
        failures.len(),
        examples.len(),
        failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Structs accept fields the schema does not list, as the TypeScript decoder does.
#[test]
fn unknown_fields_are_accepted_by_structs() {
    let openapi: Value = serde_json::from_str(OPENAPI).expect("openapi.json parses");
    let schemas = &openapi["components"]["schemas"];
    let mut checked = 0usize;
    let mut failures = Vec::new();
    for example in examples().iter().filter(|e| e.kind == "full") {
        let schema = &schemas[&example.schema];
        let is_struct = schema.get("properties").is_some()
            && schema.get("anyOf").is_none()
            && schema.get("additionalProperties").is_none_or(|v| v.is_boolean());
        let Value::Object(map) = &example.value else { continue };
        if !is_struct {
            continue;
        }
        let mut with_extra = map.clone();
        with_extra.insert("unknownExtraField".to_owned(), Value::Bool(true));
        checked += 1;
        if let Err(error) = roundtrip_as(&example.rust, &Value::Object(with_extra)) {
            failures.push(format!("{} ({}): {error}", example.schema, example.rust));
        }
    }
    eprintln!("unknown fields: {checked} struct examples checked");
    assert!(failures.is_empty(), "unknown field rejected:\n{}", failures.join("\n"));
}
