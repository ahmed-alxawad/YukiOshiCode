//! Gemini finish reasons, as the stream reports them.

use crate::event::FinishReason;

const CONTENT_FILTERS: [&str; 10] = [
    "IMAGE_SAFETY",
    "RECITATION",
    "SAFETY",
    "BLOCKLIST",
    "PROHIBITED_CONTENT",
    "SPII",
    "MODEL_ARMOR",
    "IMAGE_PROHIBITED_CONTENT",
    "IMAGE_RECITATION",
    "LANGUAGE",
];

/// Reasons Gemini ends a response with because the model failed to produce a usable answer.
const FAILURES: [&str; 6] = [
    "MALFORMED_FUNCTION_CALL",
    "UNEXPECTED_TOOL_CALL",
    "NO_IMAGE",
    "TOO_MANY_TOOL_CALLS",
    "MISSING_THOUGHT_SIGNATURE",
    "MALFORMED_RESPONSE",
];

/// Failures that a new request may get past; the others are output nobody can resume.
const RECOVERABLE: [&str; 3] =
    ["MALFORMED_RESPONSE", "MALFORMED_FUNCTION_CALL", "UNEXPECTED_TOOL_CALL"];

/// The reason when it ends the answer. An empty reason and `FINISH_REASON_UNSPECIFIED` do not.
pub fn terminal_reason(reason: Option<&str>) -> Option<&str> {
    reason.filter(|reason| !reason.is_empty() && *reason != "FINISH_REASON_UNSPECIFIED")
}

pub fn map_finish_reason(reason: Option<&str>, has_tool_calls: bool) -> FinishReason {
    match reason {
        None if has_tool_calls => FinishReason::ToolCalls,
        None => FinishReason::Unknown,
        Some("STOP") if has_tool_calls => FinishReason::ToolCalls,
        Some("STOP") => FinishReason::Stop,
        Some("MAX_TOKENS") => FinishReason::Length,
        Some(reason) if CONTENT_FILTERS.contains(&reason) => FinishReason::ContentFilter,
        Some(reason) if FAILURES.contains(&reason) => FinishReason::Error,
        Some(_) => FinishReason::Unknown,
    }
}

pub fn is_recoverable(reason: &str) -> bool {
    RECOVERABLE.contains(&reason)
}
