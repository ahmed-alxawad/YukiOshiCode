//! Classifies a provider failure reported inside an OpenAI Chat stream. The decision is the shared
//! classifier's, the same one every protocol uses; this module only gathers the frame's codes.

use serde_json::Value;

use crate::error::AiError;
use crate::http::classify::{Failure, classify as classify_failure};

/// The error codes a provider error body carries, in order, as the TypeScript reads them.
pub fn provider_codes(frame: &Value) -> Vec<String> {
    let error = frame.get("error").filter(|e| e.is_object());
    let at = |value: Option<&Value>, key: &str| {
        value.and_then(|v| v.get(key)).and_then(Value::as_str).map(str::to_owned)
    };
    let inner = error.and_then(|e| e.get("innererror"));
    let metadata = error.and_then(|e| e.get("metadata"));
    [
        at(Some(frame), "code"),
        at(Some(frame), "error_type"),
        at(error, "code"),
        at(error, "type"),
        at(error, "status"),
        at(error, "error_type"),
        at(inner, "code"),
        at(metadata, "error_type"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The error a failing event or frame becomes, classified from the status, the codes in the frame and
/// the message. The frame is kept as the error body.
pub fn classify(message: &str, status: Option<u16>, frame: &Value, body: &str) -> AiError {
    classify_failure(Failure {
        message: message.to_owned(),
        status,
        raw_body: Some(body.to_owned()),
        data: Some(frame.clone()),
        ..Failure::default()
    })
}
