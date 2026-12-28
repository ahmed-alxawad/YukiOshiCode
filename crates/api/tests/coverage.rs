//! The examples and Rust types cover every component schema of openapi.json, by name.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use yukioshi_api::generated::SCHEMA_TYPES;

const EXAMPLES: &str = include_str!("golden/examples.json");
const OPENAPI: &str = include_str!("../../../packages/protocol/openapi.json");

#[derive(serde::Deserialize)]
struct Example {
    schema: String,
    rust: String,
    kind: String,
}

fn schema_names() -> BTreeSet<String> {
    let openapi: Value = serde_json::from_str(OPENAPI).expect("openapi.json parses");
    let components = openapi["components"]["schemas"].as_object().expect("components.schemas");
    components.keys().cloned().collect()
}

/// The number of non-null members of a top-level union, or None when the schema is not a union.
fn union_size(schema: &Value) -> Option<usize> {
    let members = schema.get("anyOf")?.as_array()?;
    let non_null = members.iter().filter(|m| m.get("type") != Some(&Value::from("null"))).count();
    (non_null >= 2).then_some(non_null)
}

#[test]
fn every_component_schema_has_a_rust_type() {
    let names = schema_names();
    let mapped: BTreeMap<&str, &str> = SCHEMA_TYPES.iter().copied().collect();
    let missing: Vec<&String> = names.iter().filter(|n| !mapped.contains_key(n.as_str())).collect();
    let extra: Vec<&&str> = mapped.keys().filter(|n| !names.contains(**n)).collect();
    assert_eq!(SCHEMA_TYPES.len(), names.len(), "one Rust type per component schema");
    assert!(missing.is_empty(), "no Rust type for {missing:?}");
    assert!(extra.is_empty(), "Rust types for unknown schemas {extra:?}");
    eprintln!("component schemas with a Rust type: {}", names.len());
}

#[test]
fn every_component_schema_has_examples() {
    let names = schema_names();
    let examples: Vec<Example> = serde_json::from_str(EXAMPLES).expect("examples.json parses");
    let mut kinds: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for example in &examples {
        kinds.entry(example.schema.as_str()).or_default().insert(example.kind.as_str());
    }
    let mapped: BTreeMap<&str, &str> = SCHEMA_TYPES.iter().copied().collect();
    let mut problems = Vec::new();
    for name in &names {
        let have = kinds.get(name.as_str()).cloned().unwrap_or_default();
        for required in ["full", "nulls", "required"] {
            if !have.contains(required) {
                problems.push(format!("{name}: no {required} example"));
            }
        }
    }
    for example in &examples {
        if mapped.get(example.schema.as_str()) != Some(&example.rust.as_str()) {
            problems.push(format!("{}: example names type {}", example.schema, example.rust));
        }
    }
    assert!(problems.is_empty(), "coverage gaps:\n{}", problems.join("\n"));
    eprintln!("examples: {} for {} schemas", examples.len(), names.len());
}

#[test]
fn every_union_variant_has_an_example() {
    let openapi: Value = serde_json::from_str(OPENAPI).expect("openapi.json parses");
    let components = openapi["components"]["schemas"].as_object().expect("components.schemas");
    let examples: Vec<Example> = serde_json::from_str(EXAMPLES).expect("examples.json parses");
    let have: BTreeSet<(&str, &str)> =
        examples.iter().map(|e| (e.schema.as_str(), e.kind.as_str())).collect();
    let mut unions = 0usize;
    let mut variants = 0usize;
    let mut problems = Vec::new();
    for (name, schema) in components {
        let Some(size) = union_size(schema) else { continue };
        unions += 1;
        for index in 0..size {
            variants += 1;
            if !have.contains(&(name.as_str(), format!("variant-{index}").as_str())) {
                problems.push(format!("{name}: no variant-{index} example"));
            }
        }
    }
    assert!(problems.is_empty(), "variant gaps:\n{}", problems.join("\n"));
    eprintln!("unions: {unions}, variant examples checked: {variants}");
}
