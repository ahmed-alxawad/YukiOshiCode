//! The `openai-chat` wire protocol: Chat Completions over server-sent events.

mod body;
mod content;
mod conversation;
mod failure;
mod messages;
mod options;
mod reasoning;
mod stream;
mod usage;

use serde_json::Value;

use crate::error::AiError;
use crate::protocol::{Decoder, Protocol};
use crate::types::Request;

/// Native option keys the Chat body handles itself; the Responses-only ones are dropped here.
const NATIVE_KEYS: [&str; 17] = [
    "store",
    "metadata",
    "safetyIdentifier",
    "streamOptions",
    "topLogprobs",
    "reasoningEffort",
    "reasoningSummary",
    "include",
    "textVerbosity",
    "serviceTier",
    "truncation",
    "allowedTools",
    "maxToolCalls",
    "parallelToolCalls",
    "contextManagement",
    "reasoningMode",
    "reasoningContext",
];

pub struct OpenAiChat;

impl Protocol for OpenAiChat {
    fn body(&self, request: &Request) -> Result<Value, AiError> {
        body::body(request)
    }

    fn decoder(&self, request: &Request) -> Box<dyn Decoder> {
        let compat = request.model.compatibility.clone().unwrap_or_default();
        Box::new(
            stream::OpenAiChatDecoder::new(
                request.model.metadata_key(),
                compat.reasoning_field.as_deref(),
                compat.require_finish_reason.unwrap_or(true),
            )
            .with_custom(crate::protocols::freeform::from_request(request)),
        )
    }

    fn native_keys(&self) -> &'static [&'static str] {
        &NATIVE_KEYS
    }

    fn keeps_done(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::stream::OpenAiChatDecoder;
    use super::{body, content, messages::IdStyle};
    use crate::error::ErrorKind;
    use crate::event::{Event, FinishReason};
    use crate::protocol::Decoder;
    use crate::types::Request;

    fn decode(
        frames: &[&str],
        configured: Option<&str>,
    ) -> (Result<(), crate::error::AiError>, Vec<Event>) {
        let mut decoder = OpenAiChatDecoder::new("test", configured, true);
        let mut events = Vec::new();
        for frame in frames {
            if let Err(error) = decoder.push(frame, &mut events) {
                return (Err(error), events);
            }
        }
        (decoder.halt(&mut events), events)
    }

    fn finish_of(events: &[Event]) -> Value {
        let value = serde_json::to_value(events).unwrap_or(Value::Null);
        value
            .as_array()
            .and_then(|a| a.iter().find(|e| e["type"] == "finish"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    #[test]
    fn stream_error_status_429_is_a_rate_limit() {
        let (result, _) = decode(&[r#"{"error":{"message":"slow down","code":429}}"#], None);
        assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::RateLimit));
    }

    #[test]
    fn stream_error_with_context_code_is_an_overflow() {
        let frame = r#"{"error":{"message":"too long","code":"context_length_exceeded"}}"#;
        let (result, _) = decode(&[frame], None);
        assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::ContextOverflow));
    }

    #[test]
    fn finish_reason_error_is_a_provider_failure() {
        let frame = r#"{"choices":[{"delta":{},"finish_reason":"error"}]}"#;
        let (result, _) = decode(&[frame], None);
        let error = result.err();
        assert_eq!(error.as_ref().map(|e| e.kind), Some(ErrorKind::Provider));
        assert!(error.is_some_and(|e| e.message.contains("finish_reason: error")));
    }

    #[test]
    fn malformed_frame_is_invalid_output() {
        let (result, _) = decode(&["{not json"], None);
        assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::InvalidOutput));
    }

    #[test]
    fn stream_without_finish_reason_is_incomplete() {
        let (result, _) = decode(&[r#"{"choices":[{"delta":{"content":"hi"}}]}"#], None);
        assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::IncompleteStream));
    }

    #[test]
    fn content_after_the_finish_reason_is_refused() {
        let frames = [
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"f","arguments":"{}"}}]}}]}"#,
        ];
        let (result, _) = decode(&frames, None);
        assert_eq!(result.err().map(|e| e.kind), Some(ErrorKind::InvalidOutput));
    }

    #[test]
    fn usage_splits_cache_and_reasoning_from_the_totals() {
        let frames = [
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15,"prompt_tokens_details":{"cached_tokens":4},"completion_tokens_details":{"reasoning_tokens":2}}}"#,
        ];
        let (result, events) = decode(&frames, None);
        assert!(result.is_ok());
        let usage = finish_of(&events)["usage"].clone();
        assert_eq!(usage["inputTokens"], json!(10));
        assert_eq!(usage["outputTokens"], json!(5));
        assert_eq!(usage["nonCachedInputTokens"], json!(6));
        assert_eq!(usage["cacheReadInputTokens"], json!(4));
        assert_eq!(usage["reasoningTokens"], json!(2));
        assert_eq!(usage["totalTokens"], json!(15));
    }

    #[test]
    fn copilot_billing_becomes_usd() {
        let frames = [
            r#"{"copilot_usage":{"total_nano_aiu":100000000000},"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        ];
        let (_, events) = decode(&frames, None);
        let cost = finish_of(&events)["usage"]["cost"].clone();
        assert_eq!(cost["usd"], json!(1.0));
        assert_eq!(cost["source"], json!("provider"));
    }

    #[test]
    fn reasoning_uses_the_configured_field_name() {
        let frames = [
            r#"{"choices":[{"delta":{"reasoning":"think"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ];
        let (_, events) = decode(&frames, Some("reasoning"));
        let start = serde_json::to_value(&events[0]).unwrap_or(Value::Null);
        assert_eq!(start["type"], json!("reasoning-start"));
        assert_eq!(start["native"]["test"]["reasoningField"], json!("reasoning"));
    }

    #[test]
    fn content_filter_reports_the_blocking_category() {
        let frames = [
            r#"{"choices":[{"delta":{"copilot_annotations":{"TextCopyright":[{}]}},"finish_reason":"content_filter"}]}"#,
        ];
        let (_, events) = decode(&frames, None);
        let finish = finish_of(&events);
        assert_eq!(finish["reason"], json!("content-filter"));
        assert_eq!(finish["detail"], json!("TextCopyright"));
    }

    #[test]
    fn unknown_finish_reason_keeps_the_raw_value() {
        let frames = [r#"{"choices":[{"delta":{},"finish_reason":"odd"}]}"#];
        let (_, events) = decode(&frames, None);
        assert_eq!(finish_of(&events)["reason"], json!("unknown"));
        assert_eq!(finish_of(&events)["raw"], json!("odd"));
        assert_eq!(FinishReason::Unknown, FinishReason::Unknown);
    }

    #[test]
    fn reserved_reasoning_field_is_refused() {
        let request: Request = serde_json::from_value(json!({
            "model": { "id": "m", "provider": "p", "api": "chat-completions", "protocol": "openai-chat",
                       "compatibility": { "reasoningField": "content" } }
        }))
        .unwrap_or_default();
        let error = body::body(&request).err();
        assert_eq!(error.map(|e| e.kind), Some(ErrorKind::InvalidRequest));
    }

    #[test]
    fn mistral_ids_are_nine_alphanumerics_and_openai_ids_stop_at_forty() {
        assert_eq!(IdStyle::Mistral.apply("ab-c_1"), "abc100000");
        assert_eq!(IdStyle::Truncate40.apply(&"x".repeat(50)).len(), 40);
    }

    #[test]
    fn audio_format_names_follow_chat_conventions() {
        assert_eq!(content::audio_format("audio/mpeg"), "mp3");
        assert_eq!(content::audio_format("audio/x-wav"), "wav");
        assert_eq!(content::audio_format("audio/ogg;codecs=opus"), "ogg");
    }

    #[test]
    fn tool_file_data_urls_take_the_declared_mime() {
        let asset = content::Asset::from_tool_file("data:image/png;base64,QUJD", "image/jpeg");
        assert_eq!(asset.data_url().as_deref(), Some("data:image/jpeg;base64,QUJD"));
    }
}
