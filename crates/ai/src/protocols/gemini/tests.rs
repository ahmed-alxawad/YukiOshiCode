//! Rules the recorded cassettes do not cover, ported from `test/provider/gemini.test.ts`.

use serde_json::{Value, json};

use super::{Gemini, GeminiVertex};
use crate::error::{AiError, ErrorKind};
use crate::event::Event;
use crate::protocol::{Protocol, compile};
use crate::types::Request;

fn lookup_tool() -> Value {
    json!({ "type": "tool", "name": "lookup", "description": "Lookup data", "inputSchema": { "type": "object" } })
}

fn request(model_id: &str, extra: Value) -> Request {
    let mut value = json!({
        "model": {
            "id": model_id,
            "provider": "google",
            "api": "generate-content",
            "protocol": "gemini",
            "metadataKey": "google"
        }
    });
    if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    serde_json::from_value(value).expect("test request loads")
}

fn frame(value: Value) -> String {
    value.to_string()
}

fn decode(request: &Request, frames: &[String]) -> (Result<(), AiError>, Vec<Event>) {
    let mut decoder = Gemini.decoder(request);
    let mut events = Vec::new();
    for data in frames {
        if let Err(error) = decoder.push(data, &mut events) {
            return (Err(error), events);
        }
    }
    let halted = decoder.halt(&mut events);
    (halted, events)
}

fn values(events: &[Event]) -> Vec<Value> {
    events.iter().map(|event| serde_json::to_value(event).unwrap_or(Value::Null)).collect()
}

fn finish_of(events: &[Event]) -> Value {
    values(events).into_iter().rev().find(|event| event["type"] == "finish").unwrap_or(Value::Null)
}

fn of_type(events: &[Event], kind: &str) -> Value {
    values(events).into_iter().find(|event| event["type"] == kind).unwrap_or(Value::Null)
}

fn candidate(parts: Value, finish: Option<&str>) -> String {
    let mut candidate = json!({ "content": { "role": "model", "parts": parts } });
    if let Some(finish) = finish {
        candidate["finishReason"] = json!(finish);
    }
    frame(json!({ "candidates": [candidate] }))
}

#[test]
fn stop_maps_to_stop_and_tool_calls_to_tool_calls() {
    let plain = request("gemini-3.5-flash", json!({}));
    let (result, events) = decode(&plain, &[candidate(json!([{ "text": "Hi" }]), Some("STOP"))]);
    assert!(result.is_ok());
    assert_eq!(finish_of(&events)["reason"], json!("stop"));
    assert_eq!(finish_of(&events)["raw"], json!("STOP"));

    let (_, events) = decode(
        &plain,
        &[candidate(
            json!([{ "functionCall": { "id": "c1", "name": "lookup", "args": {} } }]),
            Some("STOP"),
        )],
    );
    assert_eq!(finish_of(&events)["reason"], json!("tool-calls"));
}

#[test]
fn length_content_filter_and_unknown_reasons_keep_the_raw_value() {
    let plain = request("gemini-3.5-flash", json!({}));
    let cases = [
        ("MAX_TOKENS", "length"),
        ("SAFETY", "content-filter"),
        ("MODEL_ARMOR", "content-filter"),
        ("LANGUAGE", "content-filter"),
        ("IMAGE_OTHER", "unknown"),
    ];
    for (raw, reason) in cases {
        let (_, events) = decode(&plain, &[candidate(json!([]), Some(raw))]);
        assert_eq!(finish_of(&events)["reason"], json!(reason), "{raw}");
        assert_eq!(finish_of(&events)["raw"], json!(raw), "{raw}");
    }
}

#[test]
fn tool_calls_without_a_finish_reason_finish_as_tool_calls_with_no_raw() {
    let tools = request("gemini-3.5-flash", json!({ "tools": [lookup_tool()] }));
    for finish in [None, Some("FINISH_REASON_UNSPECIFIED")] {
        let data = candidate(
            json!([{ "functionCall": { "name": "lookup", "args": { "query": "weather" } } }]),
            finish,
        );
        let usage =
            frame(json!({ "usageMetadata": { "promptTokenCount": 5, "candidatesTokenCount": 1 } }));
        let (_, events) = decode(&tools, &[data, usage]);
        assert_eq!(finish_of(&events)["reason"], json!("tool-calls"));
        assert_eq!(finish_of(&events).get("raw"), None);
    }
}

#[test]
fn recoverable_failure_reasons_are_retryable_and_others_are_invalid_output() {
    let plain = request("gemini-3.5-flash", json!({}));
    for reason in ["MALFORMED_RESPONSE", "MALFORMED_FUNCTION_CALL", "UNEXPECTED_TOOL_CALL"] {
        let data = frame(
            json!({ "candidates": [{ "finishReason": reason, "finishMessage": "detail" }], "responseId": "failure" }),
        );
        let (result, _) = decode(&plain, std::slice::from_ref(&data));
        let error = result.err();
        assert_eq!(error.as_ref().map(|e| e.kind), Some(ErrorKind::IncompleteStream), "{reason}");
        assert_eq!(
            error.as_ref().map(|e| e.message.clone()),
            Some(format!("Gemini stopped with {reason}"))
        );
        assert_eq!(error.and_then(|e| e.body), Some(data), "{reason}");
    }
    for reason in ["MISSING_THOUGHT_SIGNATURE", "TOO_MANY_TOOL_CALLS", "NO_IMAGE"] {
        let data = candidate(json!([]), Some(reason));
        let (result, _) = decode(&plain, std::slice::from_ref(&data));
        assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::InvalidOutput), "{reason}");
    }
}

#[test]
fn a_candidate_less_prompt_block_is_a_content_filter_with_its_feedback() {
    let plain = request("gemini-3.5-flash", json!({}));
    let feedback = json!({
        "blockReason": "FUTURE_SAFETY_REASON",
        "blockReasonMessage": "Prompt blocked",
        "safetyRatings": [{ "category": "HARM_CATEGORY_HARASSMENT", "blocked": true }]
    });
    let data = frame(json!({ "promptFeedback": feedback }));
    let (result, events) = decode(&plain, &[data]);
    assert!(result.is_ok());
    let finish = finish_of(&events);
    assert_eq!(finish["reason"], json!("content-filter"));
    assert_eq!(finish["raw"], json!("FUTURE_SAFETY_REASON"));
    assert_eq!(finish["native"]["google"]["promptFeedback"], feedback);

    let with_usage = [
        frame(json!({ "promptFeedback": { "blockReason": "SAFETY" } })),
        frame(json!({ "usageMetadata": { "promptTokenCount": 7, "totalTokenCount": 7 } })),
    ];
    let (_, events) = decode(&plain, &with_usage);
    assert_eq!(finish_of(&events)["reason"], json!("content-filter"));
    assert_eq!(finish_of(&events)["raw"], json!("SAFETY"));
    assert_eq!(finish_of(&events)["usage"]["inputTokens"], json!(7));
}

#[test]
fn thought_signatures_stay_with_their_own_blocks() {
    let tools = request("gemini-3.5-flash", json!({ "tools": [lookup_tool()] }));
    let data = candidate(
        json!([
            { "text": "thinking", "thought": true },
            { "text": "", "thought": true, "thoughtSignature": "thought_sig" },
            { "functionCall": { "id": "provider_call", "name": "lookup", "args": { "query": "weather" } }, "thoughtSignature": "tool_sig" }
        ]),
        Some("STOP"),
    );
    let (_, events) = decode(&tools, &[data]);
    assert_eq!(of_type(&events, "reasoning-start")["native"], Value::Null);
    assert_eq!(
        of_type(&events, "reasoning-end")["native"],
        json!({ "google": { "thoughtSignature": "thought_sig" } })
    );
    assert_eq!(
        of_type(&events, "tool-call")["native"],
        json!({ "google": { "thoughtSignature": "tool_sig" } })
    );
}

#[test]
fn a_signed_empty_text_part_is_flushed_at_block_close() {
    let plain = request("gemini-3.5-flash", json!({}));
    let data = candidate(
        json!([{ "text": "Working." }, { "text": "", "thoughtSignature": "tail_sig" }]),
        Some("STOP"),
    );
    let (_, events) = decode(&plain, &[data]);
    assert_eq!(of_type(&events, "text-delta")["native"], Value::Null);
    assert_eq!(
        of_type(&events, "text-end")["native"],
        json!({ "google": { "thoughtSignature": "tail_sig" } })
    );
}

#[test]
fn only_the_first_unsigned_call_of_a_gemini_3_batch_gets_the_sentinel() {
    let assistant = json!({
        "role": "assistant",
        "content": [
            { "type": "tool-call", "id": "tool_0", "name": "lookup", "input": { "query": "weather" },
              "native": { "google": { "thoughtSignature": "parallel_signature" } } },
            { "type": "tool-call", "id": "tool_1", "name": "lookup", "input": { "query": "news" } },
            { "type": "tool-call", "id": "tool_2", "name": "lookup", "input": { "query": "sports" } }
        ]
    });
    let prepared =
        compile(&Gemini, request("gemini-3.5-flash", json!({ "messages": [assistant] }))).ok();
    let body = prepared.map(|c| c.body).unwrap_or(Value::Null);
    let parts = &body["contents"][0]["parts"];
    assert_eq!(parts[0]["thoughtSignature"], json!("parallel_signature"));
    assert!(parts[1].get("thoughtSignature").is_none());
    assert!(parts[2].get("thoughtSignature").is_none());
    let unsigned = json!({ "role": "assistant", "content": [
        { "type": "tool-call", "id": "tool_0", "name": "lookup", "input": {} },
        { "type": "tool-call", "id": "tool_1", "name": "lookup", "input": {} }
    ]});
    let body = compile(&Gemini, request("gemini-3.5-flash", json!({ "messages": [unsigned] })))
        .map(|c| c.body)
        .unwrap_or(Value::Null);
    assert_eq!(
        body["contents"][0]["parts"][0]["thoughtSignature"],
        json!("skip_thought_signature_validator")
    );
    assert_eq!(
        body["contents"][0]["parts"][1]["thoughtSignature"],
        json!("skip_thought_signature_validator")
    );
}

#[test]
fn usage_counts_tool_use_prompts_once_next_to_cached_input() {
    let plain = request("gemini-3.5-flash", json!({}));
    let frames = [
        frame(json!({
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Working" }] } }],
            "usageMetadata": { "promptTokenCount": 271, "cachedContentTokenCount": 100, "toolUsePromptTokenCount": 200 }
        })),
        frame(json!({
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": " done" }] }, "finishReason": "STOP" }],
            "usageMetadata": {
                "promptTokenCount": 271, "cachedContentTokenCount": 100, "toolUsePromptTokenCount": 480,
                "candidatesTokenCount": 130, "thoughtsTokenCount": 158
            }
        })),
    ];
    let (_, events) = decode(&plain, &frames);
    let usage = finish_of(&events)["usage"].clone();
    assert_eq!(usage["inputTokens"], json!(751));
    assert_eq!(usage["nonCachedInputTokens"], json!(651));
    assert_eq!(usage["cacheReadInputTokens"], json!(100));
    assert_eq!(usage["outputTokens"], json!(288));
    assert_eq!(usage["reasoningTokens"], json!(158));
    assert_eq!(usage["totalTokens"], json!(1039));
    assert_eq!(usage["native"]["google"]["toolUsePromptTokenCount"], json!(480));
}

#[test]
fn total_usage_stays_unknown_without_its_components() {
    let plain = request("gemini-3.5-flash", json!({}));
    let frames = [frame(json!({ "usageMetadata": { "thoughtsTokenCount": 1 } }))];
    let (_, events) = decode(&plain, &frames);
    assert_eq!(finish_of(&events)["usage"]["reasoningTokens"], json!(1));
    assert_eq!(finish_of(&events)["usage"].get("totalTokens"), None);
}

#[test]
fn explicit_null_usage_counts_are_absent_not_zero() {
    let plain = request("gemini-3.5-flash", json!({}));
    let frames = [
        candidate(json!([{ "text": "Hi" }]), None),
        frame(
            json!({ "usageMetadata": { "promptTokenCount": null, "toolUsePromptTokenCount": null, "candidatesTokenCount": 5 } }),
        ),
    ];
    let (result, events) = decode(&plain, &frames);
    assert!(result.is_ok());
    let usage = finish_of(&events)["usage"].clone();
    assert_eq!(usage["outputTokens"], json!(5));
    assert_eq!(usage["totalTokens"], json!(5));
    assert_eq!(usage.get("inputTokens"), None);
}

#[test]
fn the_billed_cost_is_reported_as_provider_cost() {
    let plain = request("gemini-3.5-flash", json!({}));
    let data = frame(json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Hello" }] }, "finishReason": "STOP" }],
        "usageMetadata": { "promptTokenCount": 5, "toolUsePromptTokenCount": 3, "candidatesTokenCount": 2, "cost": 0 }
    }));
    let (_, events) = decode(&plain, &[data]);
    assert_eq!(finish_of(&events)["usage"]["cost"], json!({ "usd": 0.0, "source": "provider" }));
    assert_eq!(finish_of(&events)["usage"]["inputTokens"], json!(8));
}

#[test]
fn calls_without_ids_get_fresh_ids_and_repeated_ids_are_replaced() {
    let tools = request("gemini-3.5-flash", json!({ "tools": [lookup_tool()] }));
    let data = candidate(
        json!([
            { "functionCall": { "id": "dup", "name": "lookup", "args": { "query": "weather" } } },
            { "functionCall": { "id": "dup", "name": "lookup", "args": { "query": "news" } } },
            { "functionCall": { "name": "lookup" } }
        ]),
        Some("STOP"),
    );
    let (_, events) = decode(&tools, &[data]);
    let calls: Vec<Value> =
        values(&events).into_iter().filter(|e| e["type"] == "tool-call").collect();
    assert_eq!(calls[0]["id"], json!("dup"));
    let fresh = calls[1]["id"].as_str().unwrap_or_default().to_owned();
    let other = calls[2]["id"].as_str().unwrap_or_default().to_owned();
    assert!(
        fresh.starts_with("tool_")
            && fresh.len() == 37
            && fresh[5..].chars().all(|c| c.is_ascii_hexdigit())
    );
    assert!(other.starts_with("tool_") && other != fresh);
    assert_eq!(calls[2]["input"], json!({}));
}

#[test]
fn a_frame_that_does_not_decode_is_invalid_output() {
    let plain = request("gemini-3.5-flash", json!({}));
    for data in [
        "{not json}".to_owned(),
        frame(
            json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": 42 }] } }] }),
        ),
    ] {
        let (result, _) = decode(&plain, std::slice::from_ref(&data));
        let error = result.err();
        assert_eq!(error.as_ref().map(|e| e.kind), Some(ErrorKind::InvalidOutput));
        assert_eq!(
            error.map(|e| e.message),
            Some("Invalid google/generate-content stream event".to_owned())
        );
    }
}

#[test]
fn an_error_frame_is_classified_like_any_provider_failure() {
    let plain = request("gemini-3.5-flash", json!({}));
    let data = frame(
        json!({ "error": { "code": 429, "message": "slow down", "status": "RESOURCE_EXHAUSTED" } }),
    );
    let (result, _) = decode(&plain, &[data]);
    assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::RateLimit));
}

#[test]
fn unknown_parts_are_ignored_and_text_joins() {
    let plain = request("gemini-3.5-flash", json!({}));
    let data = candidate(
        json!([{ "text": "Hello " }, { "executableCode": { "language": "PYTHON", "code": "print('x')" } }, { "text": "world" }]),
        Some("STOP"),
    );
    let (_, events) = decode(&plain, &[data]);
    let text: String = values(&events)
        .iter()
        .filter(|e| e["type"] == "text-delta")
        .filter_map(|e| e["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(text, "Hello world");
    assert_eq!(finish_of(&events)["reason"], json!("stop"));
}

#[test]
fn a_stream_with_neither_finish_nor_usage_ends_without_a_finish_event() {
    let plain = request("gemini-3.5-flash", json!({}));
    let (result, events) = decode(&plain, &[candidate(json!([]), None)]);
    assert!(result.is_ok());
    assert!(events.is_empty());
}

#[test]
fn an_unsupported_user_part_is_refused_before_sending() {
    let bad = json!({ "role": "user", "content": [{ "type": "reasoning", "text": "x" }] });
    let error = compile(&Gemini, request("gemini-3.5-flash", json!({ "messages": [bad] }))).err();
    assert_eq!(error.map(|e| e.kind), Some(ErrorKind::InvalidRequest));
}

#[test]
fn thinking_budget_is_capped_at_half_the_output_limit() {
    let capped = request(
        "gemini-3.5-flash",
        json!({ "maxTokens": 2000, "native": { "thinkingConfig": { "thinkingBudget": 1500 } } }),
    );
    let body = compile(&Gemini, capped).map(|c| c.body).unwrap_or(Value::Null);
    assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingBudget"], json!(1000));
    let floored = request(
        "gemini-3.5-flash",
        json!({ "maxTokens": 1000, "native": { "thinkingConfig": { "thinkingBudget": 900 } } }),
    );
    let body = compile(&Gemini, floored).map(|c| c.body).unwrap_or(Value::Null);
    assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingBudget"], json!(512));
    assert_eq!(body["generationConfig"]["thinkingConfig"]["includeThoughts"], json!(true));

    let small = request(
        "gemini-3.5-flash",
        json!({ "maxTokens": 1000, "native": { "thinkingConfig": { "thinkingBudget": 300 } } }),
    );
    let body = compile(&Gemini, small).map(|c| c.body).unwrap_or(Value::Null);
    assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingBudget"], json!(300));

    let floor = request(
        "gemini-3.5-flash",
        json!({ "maxTokens": 100, "native": { "thinkingConfig": { "thinkingBudget": 90 } } }),
    );
    let body = compile(&Gemini, floor).map(|c| c.body).unwrap_or(Value::Null);
    assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingBudget"], json!(512));
}

#[test]
fn malformed_safety_settings_are_dropped_whole() {
    let mixed = request(
        "gemini-3.5-flash",
        json!({ "native": { "safetySettings": [
        { "category": "HARM_CATEGORY_HARASSMENT", "threshold": "BLOCK_NONE", "extra": 1 },
        { "category": 3 }
    ] } }),
    );
    let body = compile(&Gemini, mixed).map(|c| c.body).unwrap_or(Value::Null);
    assert!(body.get("safetySettings").is_none());

    let valid = request(
        "gemini-3.5-flash",
        json!({ "native": { "safetySettings": [
        { "category": "HARM_CATEGORY_HARASSMENT", "threshold": "BLOCK_NONE", "extra": 1 }
    ] } }),
    );
    let body = compile(&Gemini, valid).map(|c| c.body).unwrap_or(Value::Null);
    assert_eq!(
        body["safetySettings"],
        json!([{ "category": "HARM_CATEGORY_HARASSMENT", "threshold": "BLOCK_NONE" }])
    );
}

#[test]
fn tool_choice_maps_to_function_calling_modes() {
    let choices = [
        (json!({ "type": "auto" }), "AUTO", None),
        (json!({ "type": "none" }), "NONE", None),
        (json!({ "type": "required" }), "ANY", None),
        (json!({ "type": "tool", "name": "lookup" }), "ANY", Some(json!(["lookup"]))),
    ];
    for (choice, mode, allowed) in choices {
        let req = request(
            "gemini-3.5-flash",
            json!({
                "tools": [lookup_tool()],
                "toolChoice": choice
            }),
        );
        let body = compile(&Gemini, req).map(|c| c.body).unwrap_or(Value::Null);
        assert_eq!(body["toolConfig"]["functionCallingConfig"]["mode"], json!(mode));
        if let Some(allowed) = allowed {
            assert_eq!(
                body["toolConfig"]["functionCallingConfig"]["allowedFunctionNames"],
                allowed
            );
        }
    }
}

#[test]
fn legacy_models_send_tool_media_in_a_turn_of_its_own() {
    let tool_result = json!({ "role": "tool", "content": [{ "type": "tool-result", "id": "c1", "name": "read_pdf",
        "result": { "type": "content", "value": [
            { "type": "text", "text": "done" },
            { "type": "file", "uri": "data:application/pdf;base64,QUJD", "mime": "application/pdf" }
        ] } }] });
    let legacy =
        compile(&Gemini, request("gemini-2.5-flash", json!({ "messages": [tool_result.clone()] })))
            .map(|c| c.body)
            .unwrap_or(Value::Null);
    let contents = legacy["contents"].as_array().cloned().unwrap_or_default();
    assert_eq!(contents.len(), 2);
    assert!(contents[0]["parts"][0]["functionResponse"].get("parts").is_none());
    assert_eq!(contents[1]["parts"][0]["text"], json!("Attached media from tool result:"));
    assert_eq!(contents[1]["parts"][1]["inlineData"]["data"], json!("QUJD"));

    let modern =
        compile(&Gemini, request("gemini-3.5-flash", json!({ "messages": [tool_result] })))
            .map(|c| c.body)
            .unwrap_or(Value::Null);
    assert_eq!(
        modern["contents"][0]["parts"][0]["functionResponse"]["parts"][0]["inlineData"]["mimeType"],
        json!("application/pdf")
    );
}

#[test]
fn system_updates_wrap_as_escaped_user_text_after_tool_results() {
    let messages = json!([
        { "role": "user", "content": [{ "type": "text", "text": "hi" }] },
        { "role": "system", "content": [{ "type": "text", "text": "a < b & c" }] }
    ]);
    let body = compile(&Gemini, request("gemini-3.5-flash", json!({ "messages": messages })))
        .map(|c| c.body)
        .unwrap_or(Value::Null);
    assert_eq!(body["contents"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        body["contents"][0]["parts"][1]["text"],
        json!("<system-update>\na &lt; b &amp; c\n</system-update>")
    );
}

#[test]
fn vertex_sends_labels_and_moves_the_service_tier_to_a_header() {
    let req = request(
        "gemini-3.5-flash",
        json!({ "native": {
        "serviceTier": "flex",
        "labels": { "team": "core", "count": 3 }
    } }),
    );
    let body = GeminiVertex.body(&req).unwrap_or(Value::Null);
    assert!(body.get("serviceTier").is_none());
    assert_eq!(body["labels"], json!({ "team": "core" }));
    assert_eq!(
        GeminiVertex.headers(&req),
        vec![("x-vertex-ai-llm-shared-request-type".to_owned(), "flex".to_owned())]
    );
    assert!(GeminiVertex.native_keys().contains(&"labels"));
    assert!(!Gemini.native_keys().contains(&"labels"));
}

#[test]
fn unknown_native_options_merge_under_generation_config() {
    let req = request(
        "gemini-3.5-flash",
        json!({ "temperature": 0.2, "native": { "responseMimeType": "application/json" } }),
    );
    let body = compile(&Gemini, req).map(|c| c.body).unwrap_or(Value::Null);
    assert_eq!(body["generationConfig"]["responseMimeType"], json!("application/json"));
    assert_eq!(body["generationConfig"]["temperature"], json!(0.2));
}

#[test]
fn a_frame_without_candidates_is_a_no_op() {
    let plain = request("gemini-3.5-flash", json!({}));
    let mut decoder = Gemini.decoder(&plain);
    let mut events = Vec::new();
    assert!(decoder.push("{}", &mut events).is_ok());
    assert!(decoder.halt(&mut events).is_ok());
    assert_eq!(of_type(&events, "finish"), Value::Null);
}
