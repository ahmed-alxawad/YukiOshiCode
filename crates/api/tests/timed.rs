//! Times a list of 10,000 session messages: parse, then serialise again.

use std::time::Instant;

use serde_json::Value;
use yukioshi_api::generated::SessionMessageInfo;

const EXAMPLES: &str = include_str!("golden/examples.json");
const COUNT: usize = 10_000;

#[derive(serde::Deserialize)]
struct Example {
    schema: String,
    kind: String,
    value: Value,
}

#[test]
fn ten_thousand_session_messages_parse_and_serialise() {
    let examples: Vec<Example> = serde_json::from_str(EXAMPLES).expect("examples.json parses");
    let variants: Vec<&Value> = examples
        .iter()
        .filter(|e| e.schema == "Session.Message.Info" && e.kind.starts_with("variant-"))
        .map(|e| &e.value)
        .collect();
    assert!(!variants.is_empty(), "session message variants exist");
    let items: Vec<Value> = (0..COUNT).map(|i| variants[i % variants.len()].clone()).collect();
    let input = serde_json::to_string(&items).expect("list serialises");

    let started = Instant::now();
    let typed: Vec<SessionMessageInfo> = serde_json::from_str(&input).expect("list parses");
    let output = serde_json::to_string(&typed).expect("list serialises again");
    let elapsed = started.elapsed();

    eprintln!(
        "{COUNT} session messages, {} variants: input {} bytes, parse and serialise {elapsed:?}",
        variants.len(),
        input.len()
    );
    let back: Vec<Value> = serde_json::from_str(&output).expect("output parses");
    assert_eq!(back, items);
}
