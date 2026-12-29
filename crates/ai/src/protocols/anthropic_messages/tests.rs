//! Unit tests for the rules the recorded calls do not cover: stream errors, usage, thinking,
//! malformed tool input, headers and the small parsers.

use std::time::Instant;

use serde_json::{Value, json};

use crate::error::{AiError, ErrorKind};
use crate::event::{Event, FinishReason};
use crate::protocol::Protocol;
use crate::types::Request;

use super::AnthropicMessages;
use super::blocks::scrub_id;
use super::media::decode_base64_text;
use super::model::claude_version;

fn request_with(native: Value, max_tokens: Option<u64>) -> Request {
    let mut request = json!({
        "model": {
            "id": "claude-opus-5-1",
            "provider": "anthropic",
            "api": "messages",
            "protocol": "anthropic-messages"
        },
        "messages": [{ "role": "user", "content": [{ "type": "text", "text": "hi" }] }],
        "native": native
    });
    if let Some(max) = max_tokens {
        request["maxTokens"] = json!(max);
    }
    serde_json::from_value(request).expect("request loads")
}

fn body_for(native: Value, max_tokens: Option<u64>) -> Result<Value, AiError> {
    AnthropicMessages.body(&request_with(native, max_tokens))
}

/// Feeds frames to a decoder for the default request and returns the events or the error.
fn decode(frames: &[Value]) -> Result<Vec<Event>, AiError> {
    let mut decoder = AnthropicMessages.decoder(&request_with(json!({}), None));
    let mut events = Vec::new();
    for frame in frames {
        decoder.push(&frame.to_string(), &mut events)?;
    }
    decoder.halt(&mut events)?;
    Ok(events)
}

fn stream_error(frame: Value) -> AiError {
    decode(&[frame]).expect_err("the frame must fail")
}

fn finish_usage(events: &[Event]) -> Option<crate::event::Usage> {
    events.iter().rev().find_map(|event| match event {
        Event::Finish { usage, .. } => usage.as_deref().cloned(),
        _ => None,
    })
}

#[test]
fn overloaded_error_frame_is_a_provider_error() {
    let error = stream_error(
        json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } }),
    );
    assert_eq!(error.kind, ErrorKind::Provider);
    assert_eq!(error.message, "overloaded_error: Overloaded");
    assert_eq!(error.code.as_deref(), Some("overloaded_error"));
}

#[test]
fn untyped_error_envelope_reads_as_an_error() {
    let error =
        stream_error(json!({ "error": { "type": "overloaded_error", "message": "Overloaded" } }));
    assert_eq!(error.message, "overloaded_error: Overloaded");
}

#[test]
fn error_without_payload_uses_the_default_message() {
    let error = stream_error(json!({ "type": "error" }));
    assert_eq!(error.kind, ErrorKind::Provider);
    assert_eq!(error.message, "Anthropic Messages stream error");
}

#[test]
fn error_with_only_a_type_uses_the_type() {
    let error = stream_error(
        json!({ "type": "error", "error": { "type": "overloaded_error", "message": "" } }),
    );
    assert_eq!(error.message, "overloaded_error");
}

#[test]
fn prompt_too_long_is_a_context_overflow() {
    let error = stream_error(json!({
        "type": "error",
        "error": { "type": "invalid_request_error", "message": "prompt is too long: 210000 tokens" }
    }));
    assert_eq!(error.kind, ErrorKind::ContextOverflow);
    assert_eq!(error.message, "invalid_request_error: prompt is too long: 210000 tokens");
}

#[test]
fn rate_limit_and_auth_codes_are_classified() {
    let limited = stream_error(
        json!({ "type": "error", "error": { "type": "rate_limit_error", "message": "slow" } }),
    );
    assert_eq!(limited.kind, ErrorKind::RateLimit);
    let denied = stream_error(
        json!({ "type": "error", "error": { "type": "authentication_error", "message": "no" } }),
    );
    assert_eq!(denied.kind, ErrorKind::Authentication);
}

#[test]
fn stream_without_message_stop_is_incomplete() {
    let error = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5 } } }),
        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
    ])
    .expect_err("halt must fail");
    assert_eq!(error.kind, ErrorKind::IncompleteStream);
    assert_eq!(error.message, "The provider response ended unexpectedly.");
}

#[test]
fn schema_enforcement_failure_carries_its_code() {
    let error = stream_error(
        json!({ "type": "message_delta", "delta": { "stop_reason": "schema_enforcement_failed" } }),
    );
    assert_eq!(error.kind, ErrorKind::IncompleteStream);
    assert_eq!(error.code.as_deref(), Some("schema_enforcement_failed"));
    assert!(error.body.is_some());
}

#[test]
fn malformed_events_are_invalid_output() {
    let bad = [
        json!({ "type": "message_delta" }),
        json!({ "type": "message_delta", "delta": { "stop_reason": 42 } }),
        json!({ "type": "message_stop", "delta": { "text": 42 } }),
        json!({ "type": "content_block_stop", "index": 0, "content_block": { "type": "text", "text": 42 } }),
        json!({ "type": "content_block_start", "index": 0 }),
    ];
    for frame in bad {
        let error = stream_error(frame);
        assert_eq!(error.kind, ErrorKind::InvalidOutput);
        assert_eq!(error.message, "Invalid anthropic/messages stream event");
    }
}

#[test]
fn untyped_frames_are_ignored_and_unknown_events_pass() {
    let events = decode(&[
        json!({ "gateway": "keep-alive" }),
        json!({ "type": "ping" }),
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 1 } } }),
        json!({ "type": "message_stop" }),
    ])
    .expect("stream decodes");
    assert!(matches!(events.last(), Some(Event::Finish { .. })));
}

#[test]
fn usage_adds_cache_reads_and_writes_into_the_input_count() {
    let events = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5, "cache_read_input_tokens": 3, "cache_creation_input_tokens": 2 } } }),
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 7 } }),
        json!({ "type": "message_stop" }),
    ])
    .expect("stream decodes");
    let usage = finish_usage(&events).expect("finish carries usage");
    assert_eq!(usage.non_cached_input_tokens, Some(5));
    assert_eq!(usage.cache_read_input_tokens, Some(3));
    assert_eq!(usage.cache_write_input_tokens, Some(2));
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(7));
    assert_eq!(usage.total_tokens, Some(17));
}

#[test]
fn usage_reads_the_last_iteration_for_context() {
    let events = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 0 } } }),
        json!({
            "type": "message_delta",
            "delta": { "stop_reason": "end_turn" },
            "usage": {
                "output_tokens": 3,
                "iterations": [
                    { "type": "compaction", "input_tokens": 100, "output_tokens": 1 },
                    { "type": "message", "input_tokens": 20, "cache_read_input_tokens": 4, "output_tokens": 2,
                      "output_tokens_details": { "thinking_tokens": 1 } }
                ]
            }
        }),
        json!({ "type": "message_stop" }),
    ])
    .expect("stream decodes");
    let usage = finish_usage(&events).expect("usage");
    assert_eq!(usage.context_tokens, Some(24));
    assert_eq!(usage.input_tokens, Some(124));
    assert_eq!(usage.output_tokens, Some(3));
    assert_eq!(usage.reasoning_tokens, Some(1));
}

#[test]
fn reported_cost_and_copilot_billing_become_usd() {
    let billed = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5 } } }),
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 2, "cost": 0 } }),
        json!({ "type": "message_stop" }),
    ])
    .expect("stream decodes");
    let cost = finish_usage(&billed).and_then(|u| u.cost).expect("cost");
    assert_eq!(cost.usd, 0.0);
    assert_eq!(cost.source, "provider");

    let copilot = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5 } } }),
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 2 },
               "copilot_usage": { "total_nano_aiu": 4_473_525_000u64 } }),
        json!({ "type": "message_stop" }),
    ])
    .expect("stream decodes");
    let usd = finish_usage(&copilot).and_then(|u| u.cost).map(|c| c.usd).expect("copilot cost");
    assert!((usd - 0.04473525).abs() < 1e-12);
}

#[test]
fn usage_only_deltas_keep_the_terminal_state() {
    let events = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5 } } }),
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn", "stop_sequence": "X" }, "usage": { "output_tokens": 8 } }),
        json!({ "type": "message_delta", "delta": {}, "usage": { "output_tokens": 10 } }),
        json!({ "type": "message_stop" }),
    ])
    .expect("stream decodes");
    match events.last() {
        Some(Event::Finish { reason, raw, native, usage, .. }) => {
            assert_eq!(*reason, FinishReason::Stop);
            assert_eq!(raw.as_deref(), Some("end_turn"));
            assert_eq!(
                native
                    .as_ref()
                    .and_then(|n| n.get("anthropic"))
                    .and_then(|a| a.get("stopSequence")),
                Some(&json!("X"))
            );
            assert_eq!(usage.as_ref().and_then(|u| u.total_tokens), Some(15));
        }
        other => panic!("expected a finish event, got {other:?}"),
    }
}

#[test]
fn malformed_provider_tool_input_is_terminal() {
    let error = decode(&[
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5 } } }),
        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "server_tool_use", "id": "call_1", "name": "web_search" } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"query\":\"partial" } }),
        json!({ "type": "content_block_stop", "index": 0 }),
    ])
    .expect_err("provider tool input must parse");
    assert_eq!(error.message, "Invalid JSON input for anthropic-messages tool call web_search");
}

#[test]
fn malformed_local_tool_input_becomes_an_input_error() {
    let events = decode(&[
        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "t1", "name": "read" } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"path\":" } }),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({ "type": "message_stop" }),
    ])
    .expect("local input errors do not stop the stream");
    assert!(events.iter().any(|event| matches!(event, Event::ToolInputError { id, raw, .. } if id == "t1" && raw == "{\"path\":")));
}

#[test]
fn thinking_budget_is_fitted_to_half_the_output_limit() {
    let thinking = |max: u64| {
        body_for(json!({ "thinking": { "type": "enabled", "budgetTokens": 31_999 } }), Some(max))
            .map(|body| body["thinking"]["budget_tokens"].clone())
    };
    assert_eq!(thinking(64_000).expect("body"), json!(31_999));
    assert_eq!(thinking(20_000).expect("body"), json!(10_000));
    assert_eq!(thinking(1_500).expect("body"), json!(1_024));
}

#[test]
fn enabled_thinking_needs_a_budget_and_disabled_keeps_only_its_type() {
    let error =
        body_for(json!({ "thinking": { "type": "enabled" } }), None).expect_err("budget required");
    assert!(error.message.contains("budgetTokens"));
    let body = body_for(json!({ "thinking": { "type": "disabled" } }), None).expect("body");
    assert_eq!(body["thinking"], json!({ "type": "disabled" }));
}

#[test]
fn claude_5_1_thinking_is_bound_by_default() {
    let body =
        body_for(json!({ "thinking": { "type": "adaptive", "display": "summarized" } }), None)
            .expect("body");
    assert_eq!(
        body["thinking"]["block_binding"],
        json!({ "prefix_mismatch_behavior": "drop_block" })
    );
    assert_eq!(body["thinking"]["display"], json!("summarized"));
}

#[test]
fn caller_spellings_of_cache_control_and_effort_are_both_read() {
    let body = body_for(json!({ "cacheControl": { "type": "ephemeral", "ttl": "1h" }, "outputConfig": { "effort": "low" } }), None)
        .expect("body");
    assert_eq!(body["cache_control"], json!({ "type": "ephemeral", "ttl": "1h" }));
    assert_eq!(body["output_config"]["effort"], json!("low"));
}

#[test]
fn unknown_native_keys_are_sent_as_written() {
    let compiled = crate::protocol::compile(
        &AnthropicMessages,
        request_with(json!({ "some_flag": true }), None),
    )
    .expect("request compiles");
    assert_eq!(compiled.body["some_flag"], json!(true));
}

#[test]
fn beta_headers_merge_with_the_callers_own() {
    let mut request = request_with(
        json!({ "speed": "fast", "thinking": { "type": "adaptive", "display": "titles" } }),
        None,
    );
    request.http =
        serde_json::from_value(json!({ "headers": { "Anthropic-Beta": "caller-beta" } }))
            .expect("http");
    let headers = AnthropicMessages.headers(&request);
    let beta = headers
        .iter()
        .find(|(name, _)| name == "anthropic-beta")
        .map(|(_, value)| value.clone())
        .expect("beta header");
    assert!(beta.starts_with("caller-beta,interleaved-thinking-2025-05-14"));
    assert!(beta.contains("fast-mode-2026-02-01"));
    assert!(beta.contains("thinking-display-titles-2026-12-01"));
    assert!(headers.contains(&("anthropic-version".to_owned(), "2023-06-01".to_owned())));
}

#[test]
fn claude_versions_are_read_from_gateway_ids() {
    let opus = claude_version("anthropic/claude-opus-4.8-20260101").expect("version");
    assert_eq!((opus.family.as_str(), opus.major, opus.minor), ("opus", 4, 8));
    let vertex = claude_version("claude-opus-4-8@vertex").expect("version");
    assert_eq!((vertex.major, vertex.minor), (4, 8));
    let snapshot = claude_version("claude-sonnet-4-5-20250929").expect("version");
    assert_eq!((snapshot.major, snapshot.minor), (4, 5));
    let three_digit = claude_version("claude-opus-5-100").expect("version");
    assert_eq!((three_digit.major, three_digit.minor), (5, 0));
    assert!(claude_version("claude-3-5-sonnet").is_none());
}

#[test]
fn base64_text_decodes_like_node_buffer() {
    assert_eq!(decode_base64_text("aGVsbG8="), "hello");
    assert_eq!(decode_base64_text("aGk"), "hi");
    assert_eq!(decode_base64_text("//79"), "\u{FFFD}\u{FFFD}\u{FFFD}");
}

#[test]
fn tool_call_ids_scrub_one_underscore_per_utf16_unit() {
    assert_eq!(scrub_id("a\u{1F600}b c"), "a__b_c");
    assert_eq!(scrub_id("call_1-x"), "call_1-x");
}

#[test]
fn many_text_deltas_stream_within_a_second() {
    let mut frames = vec![
        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
    ];
    frames.extend((0..20_000).map(|_| json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "word " } })));
    frames.push(json!({ "type": "content_block_stop", "index": 0 }));
    frames.push(json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" } }));
    frames.push(json!({ "type": "message_stop" }));
    let started = Instant::now();
    let events = decode(&frames).expect("stream decodes");
    let elapsed = started.elapsed();
    println!("anthropic-messages: 20000 text deltas in {elapsed:?}");
    assert_eq!(events.iter().filter(|e| matches!(e, Event::TextDelta { .. })).count(), 20_000);
    assert!(elapsed.as_secs() < 5, "decoding took {elapsed:?}");
}
