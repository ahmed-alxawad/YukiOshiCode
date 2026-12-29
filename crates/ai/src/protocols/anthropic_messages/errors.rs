//! Error constructors for this protocol, and the classification of stream error frames.

use serde_json::Value;

use crate::error::{AiError, ErrorKind};
use crate::http::classify::{Failure, classify};

const EVENT_INVALID: &str = "Invalid anthropic/messages stream event";
const STREAM_ERROR: &str = "Anthropic Messages stream error";

/// An output the protocol cannot decode.
pub fn invalid_event(data: &str) -> AiError {
    AiError::invalid_output(EVENT_INVALID, Some(data))
}

/// A stream event that breaks the protocol's own rules, without the frame that carried it.
pub fn invalid_stream(message: impl Into<String>) -> AiError {
    AiError::invalid_output(message, None)
}

/// A request option that does not have the shape the protocol takes.
pub fn invalid_option(path: &str, reason: &str) -> AiError {
    AiError::invalid_request(format!("Invalid Anthropic Messages option {path}: {reason}"))
}

/// An assistant part this protocol cannot replay.
pub fn unsupported_assistant() -> AiError {
    AiError::invalid_request(
        "Anthropic Messages assistant messages only support text, reasoning, and tool-call content for now",
    )
}

/// The message of an `error` frame: `type: message` when both are present.
pub fn provider_message(kind: Option<&str>, message: Option<&str>) -> String {
    match (non_empty(kind), non_empty(message)) {
        (Some(kind), Some(message)) => format!("{kind}: {message}"),
        (None, Some(message)) => message.to_owned(),
        (Some(kind), None) => kind.to_owned(),
        (None, None) => STREAM_ERROR.to_owned(),
    }
}

/// Builds the error of an `error` frame. The shared classifier decides the class from the frame's
/// type, its message and the frame itself; the type is kept as the error code.
pub fn stream_error(kind: Option<&str>, message: &str, body: &str) -> AiError {
    let mut error = classify(Failure {
        message: message.to_owned(),
        raw_body: Some(body.to_owned()),
        data: serde_json::from_str::<Value>(body).ok(),
        ..Failure::default()
    });
    error.code = kind.map(str::to_owned);
    error
}

/// The error of a stream that stopped on `schema_enforcement_failed`.
pub fn schema_failure(data: &str) -> AiError {
    let mut error = AiError::new(
        ErrorKind::IncompleteStream,
        "Anthropic Messages stopped with schema_enforcement_failed",
    )
    .with_code(Some("schema_enforcement_failed".to_owned()));
    error.body = Some(data.to_owned());
    error
}

fn non_empty(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}
