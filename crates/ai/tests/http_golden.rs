//! Compares the transport's partial JSON, SSE framing, failure classification, failed-response
//! messages and timeout parsing with the outputs recorded from the TypeScript package by
//! `tests/golden/make-http.ts`. Every mismatch is listed before the test fails.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use yukioshi_ai::error::HttpContext;
use yukioshi_ai::http::classify::{Failure, classify};
use yukioshi_ai::http::client::parse_timeouts;
use yukioshi_ai::http::errors::{FailedResponse, failed_response, is_retryable, normalize_headers};
use yukioshi_ai::http::partial_json;
use yukioshi_ai::http::sse::{SseDecoder, SseFilter};

fn golden(name: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn headers_of(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
        .collect()
}

#[test]
fn partial_json_matches_typescript() {
    let mut differences = Vec::new();
    for case in golden("http-partial-json.json") {
        let input = case["input"].as_str().unwrap_or_default();
        let expected = &case["value"];
        let actual = partial_json::parse(input).unwrap_or(Value::Null);
        if &actual != expected {
            differences.push(format!("input {input:?}: expected {expected}, got {actual}"));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn sse_framing_matches_typescript_at_every_split() {
    let mut differences = Vec::new();
    let cases = golden("http-sse.json");
    for case in &cases {
        let name = case["name"].as_str().unwrap_or_default();
        let filter =
            SseFilter { keep_done: case["keepDone"].as_bool().unwrap_or(false), events: None };
        let mut decoder = SseDecoder::new(filter);
        let mut payloads = Vec::new();
        for chunk in case["chunks"].as_array().into_iter().flatten() {
            let bytes = hex_decode(chunk.as_str().unwrap_or_default());
            if let Err(error) = decoder.feed(&bytes, &mut payloads) {
                differences.push(format!("{name}: {error}"));
            }
        }
        let expected: Vec<String> = case["expected"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| item.as_str().unwrap_or_default().to_owned())
            .collect();
        if payloads != expected {
            differences.push(format!("{name}: expected {expected:?}, got {payloads:?}"));
        }
    }
    assert!(!cases.is_empty());
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn hex_decode(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .filter_map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

#[test]
fn classification_matches_typescript() {
    let mut differences = Vec::new();
    for case in golden("http-classify.json") {
        let input = &case["input"];
        let message = input["message"].as_str().unwrap_or_default().to_owned();
        let status = input["status"].as_u64().and_then(|value| u16::try_from(value).ok());
        let raw_body = input["rawBody"].as_str().map(str::to_owned);
        let http = input["headers"].as_object().map(|_| HttpContext {
            url: "https://api.test/v1/chat".to_owned(),
            status: status.unwrap_or(500),
            headers: headers_of(&input["headers"]),
        });
        let retry_after_ms = input["headers"]["retry-after-ms"]
            .as_str()
            .and_then(|value| value.parse().ok())
            .or_else(|| input["headers"]["retry-after"].as_str().map(|_| 7000));
        let data = raw_body.as_deref().and_then(|text| serde_json::from_str(text).ok());
        let error = classify(Failure { message, status, raw_body, data, http, retry_after_ms });
        let tag = error.kind.tag();
        let expected_tag = case["tag"].as_str().unwrap_or_default();
        let expected_retryable = case["retryable"].as_bool().unwrap_or(false);
        if tag != expected_tag || is_retryable(&error) != expected_retryable {
            differences.push(format!(
                "{input}: expected {expected_tag}/{expected_retryable}, got {tag}/{}",
                is_retryable(&error)
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn failed_response_messages_match_typescript() {
    let mut differences = Vec::new();
    for case in golden("http-executor.json") {
        let input = &case["input"];
        let headers = normalize_headers(
            input["headers"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| (name.as_str(), value.as_str().unwrap_or_default())),
        );
        let status = u16::try_from(input["status"].as_u64().unwrap_or(500)).unwrap_or(500);
        let url = input["url"].as_str().unwrap_or_default();
        let body = input["body"].as_str();
        let error = failed_response(&FailedResponse {
            method: "POST",
            url,
            status,
            headers: &headers,
            body,
            now_unix_ms: 0,
        });
        let expected_message = case["message"].as_str().unwrap_or_default();
        let expected_tag = case["tag"].as_str().unwrap_or_default();
        if error.message != expected_message || error.kind.tag() != expected_tag {
            differences.push(format!(
                "status {status}: expected {expected_tag} {expected_message:?}, got {} {:?}",
                error.kind.tag(),
                error.message
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn timeouts_match_typescript() {
    let mut differences = Vec::new();
    for case in golden("http-timeouts.json") {
        let input = match &case["input"] {
            Value::String(marker) if marker == "__undefined__" => None,
            other => Some(other.clone()),
        };
        let parsed = parse_timeouts(input.as_ref());
        let valid = case["valid"].as_bool().unwrap_or(false);
        match (valid, parsed) {
            (false, Err(_)) => {}
            (true, Ok(timeouts)) => {
                let millis =
                    |value: Option<std::time::Duration>| value.map(|d| d.as_millis() as u64);
                let actual = json!({
                    "total": millis(timeouts.total),
                    "headers": millis(timeouts.headers),
                    "chunk": millis(timeouts.chunk),
                });
                let expected = json!({
                    "total": case["total"],
                    "headers": case["headers"],
                    "chunk": case["chunk"],
                });
                if actual != expected {
                    differences.push(format!("{input:?}: expected {expected}, got {actual}"));
                }
            }
            (expected, actual) => {
                differences
                    .push(format!("{input:?}: expected valid={expected}, got {}", actual.is_ok()));
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
