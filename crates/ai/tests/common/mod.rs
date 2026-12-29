//! Replays the calls recorded from the TypeScript package (`tests/golden/make.ts`) against
//! the cassettes: the request body must equal the recorded one and the events must match.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yukioshi_ai::{Event, Request, compile, protocols, stream::partial_input};

struct Failure {
    case: String,
    why: String,
}

fn recordings() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/ai/test/fixtures/recordings")
}

/// The `data:` payloads of a recorded server-sent event body.
fn sse_data(body: &str, keep_done: bool) -> Vec<String> {
    body.replace("\r\n", "\n")
        .split("\n\n")
        .filter_map(|block| {
            let lines: Vec<&str> = block
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|data| data.strip_prefix(' ').unwrap_or(data))
                .collect();
            let data = lines.join("\n");
            let skip = data.is_empty()
                || data == "null"
                || data == ": keepalive"
                || (data == "[DONE]" && !keep_done);
            (!skip).then_some(data)
        })
        .collect()
}

/// TypeScript keeps a parsed partial input on each tool input delta.
fn as_typescript(events: Vec<Event>) -> Vec<Value> {
    let mut raw: HashMap<String, String> = HashMap::new();
    events
        .into_iter()
        .map(|event| {
            let parsed = match &event {
                Event::ToolInputDelta { id, text, .. } => {
                    let collected = raw.entry(id.clone()).or_default();
                    collected.push_str(text);
                    Some(partial_input(collected))
                }
                _ => None,
            };
            let mut value = serde_json::to_value(event).expect("event serializes");
            if let Some(parsed) = parsed {
                value["input"] = parsed;
            }
            value
        })
        .collect()
}

fn replay(call: &Value, cassette: &Value) -> Result<(), String> {
    let interaction = &cassette["interactions"][call["index"].as_u64().expect("index") as usize];
    let request: Request = serde_json::from_value(call["request"].clone())
        .map_err(|e| format!("request does not load: {e}"))?;
    let id = request.model.protocol.clone();
    let protocol = protocols::for_id(&id).ok_or("unknown protocol")?;
    let compiled = compile(protocol, request).map_err(|e| format!("compile: {e}"))?;
    let recorded: Value =
        serde_json::from_str(interaction["request"]["body"].as_str().expect("body"))
            .expect("recorded body is JSON");
    let mut body = compiled.body.clone();
    if let Some(extra) = compiled.request.http.as_ref().and_then(|h| h.body.clone()) {
        yukioshi_ai::shared::merge_json(&mut body, Value::Object(extra));
    }
    if body != recorded {
        return Err(format!("body differs at {}", first_difference(&recorded, &body, "$")));
    }
    let response = &interaction["response"];
    let text = response["body"].as_str().unwrap_or_default();
    let status = response["status"].as_u64().unwrap_or(200);
    let mut events = Vec::new();
    if status >= 400 || response["bodyEncoding"] == "base64" {
        return Ok(());
    }
    let mut decoder = protocol.decoder(&compiled.request);
    let mut error = None;
    for data in sse_data(text, protocol.keeps_done()) {
        if let Err(e) = decoder.push(&data, &mut events) {
            error = Some(e);
            break;
        }
        if decoder.done() {
            break;
        }
    }
    if error.is_none() {
        error = decoder.halt(&mut events).err();
    }
    let expected = call["events"].as_array().cloned().unwrap_or_default();
    match (&call["error"], error) {
        (Value::Null, Some(e)) => return Err(format!("decode: {e}")),
        (expected, None) if !expected.is_null() => return Err("error expected".to_owned()),
        (expected, Some(e)) if expected["tag"] != e.kind.tag() => {
            return Err(format!("error class {} != {}", e.kind.tag(), expected["tag"]));
        }
        _ => {}
    }
    let actual = as_typescript(events);
    for (index, pair) in expected.iter().zip(&actual).enumerate() {
        if pair.0 != pair.1 {
            return Err(format!(
                "event {index} differs at {}",
                first_difference(pair.0, pair.1, "$")
            ));
        }
    }
    if expected.len() != actual.len() {
        return Err(format!("{} events, expected {}", actual.len(), expected.len()));
    }
    Ok(())
}

fn first_difference(expected: &Value, actual: &Value, path: &str) -> String {
    let short = |v: &Value| v.to_string().chars().take(200).collect::<String>();
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
                match (a.get(key), b.get(key)) {
                    (Some(x), Some(y)) if x == y => {}
                    (Some(x), Some(y)) => return first_difference(x, y, &format!("{path}.{key}")),
                    (Some(x), None) => return format!("{path}.{key}: missing {}", short(x)),
                    (_, y) => {
                        return format!("{path}.{key}: extra {}", y.map(short).unwrap_or_default());
                    }
                }
            }
            path.to_owned()
        }
        (Value::Array(a), Value::Array(b)) => {
            for (index, (x, y)) in a.iter().zip(b).enumerate() {
                if x != y {
                    return first_difference(x, y, &format!("{path}[{index}]"));
                }
            }
            format!("{path}: length {} != {}", b.len(), a.len())
        }
        _ => format!("{path}: expected {} got {}", short(expected), short(actual)),
    }
}

/// Replays every recorded call of one protocol and fails listing what differs.
pub fn check_protocol(protocol: &str) {
    let calls: Vec<Value> =
        serde_json::from_str(include_str!("../golden/calls.json")).expect("golden calls parse");
    let mut total = 0;
    let mut failures = Vec::new();
    for call in calls.iter().filter(|c| c["request"]["model"]["protocol"] == protocol) {
        total += 1;
        let name = call["cassette"].as_str().expect("cassette");
        let case = format!("{name}#{}", call["index"]);
        let text = std::fs::read_to_string(recordings().join(name)).expect("cassette reads");
        let cassette: Value = serde_json::from_str(&text).expect("cassette parses");
        if let Err(why) = replay(call, &cassette) {
            failures.push(Failure { case, why });
        }
    }
    println!("{protocol}: {} of {total} recorded calls pass", total - failures.len());
    for failure in &failures {
        println!("  {}: {}", failure.case, failure.why);
    }
    assert!(total > 0, "no recorded calls for {protocol}");
    assert!(failures.is_empty(), "{} of {total} fail for {protocol}", failures.len());
}
