//! Errors a Responses stream reports, with the message, code and status the frame carries.

use serde_json::Value;

use crate::error::{AiError, ErrorKind};
use crate::http::classify::{Failure, classify};

/// The message and code an error frame carries, wherever the gateway put them.
pub struct Detail {
    pub message: Option<String>,
    pub code: Option<String>,
}

/// Text from a string or a number; an empty string counts as missing.
fn as_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Error details from the top level, `error`, or `response.error`. Top-level fields win.
pub fn error_detail(frame: &Value) -> Detail {
    let raw =
        frame.get("error").filter(|e| !e.is_null()).or_else(|| frame.get("response")?.get("error"));
    let nested = match raw {
        Some(Value::String(text)) => Some(serde_json::json!({ "message": text })),
        Some(value) if value.is_object() => Some(value.clone()),
        _ => None,
    };
    let nested_text = |key: &str| nested.as_ref().and_then(|n| as_text(n.get(key)));
    Detail {
        message: as_text(frame.get("message")).or_else(|| nested_text("message")),
        code: as_text(frame.get("code")).or_else(|| nested_text("code")),
    }
}

/// The failure a failing frame becomes. A bare `error` frame with nothing else is a provider failure.
pub fn provider_failure(frame: &Value, fallback: &str) -> AiError {
    let detail = error_detail(frame);
    let summary = match (&detail.message, &detail.code) {
        (Some(message), Some(code)) => Some(format!("{code}: {message}")),
        (message, code) => message.clone().or_else(|| code.clone()),
    };
    let body = serde_json::to_string(frame).unwrap_or_default();
    let message = summary
        .clone()
        .unwrap_or_else(|| if body == "{}" { fallback.to_owned() } else { body.clone() });
    let status = frame
        .get("status")
        .and_then(Value::as_u64)
        .or_else(|| frame.get("status_code").and_then(Value::as_u64))
        .and_then(|s| u16::try_from(s).ok());
    let bare = frame.get("type") == Some(&Value::String("error".to_owned()))
        && frame.get("error").is_none()
        && frame.get("response").is_none()
        && summary.is_none()
        && status.is_none();
    if bare {
        let mut error = AiError::new(ErrorKind::Provider, message);
        error.code = detail.code;
        error.body = Some(body);
        return error;
    }
    classify(Failure { message, status, raw_body: Some(body), ..Failure::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use serde_json::json;

    #[test]
    fn a_bare_error_frame_keeps_its_code_as_a_provider_failure() {
        let frame = json!({ "type": "error", "code": "server_error", "message": "try again" });
        let error = provider_failure(&frame, "fallback");
        assert_eq!(error.kind, ErrorKind::Provider);
        assert_eq!(error.code.as_deref(), Some("server_error"));
    }

    #[test]
    fn a_failed_response_takes_its_message_from_the_nested_error() {
        let frame = json!({
            "type": "response.failed",
            "response": { "error": { "code": "rate_limit_exceeded", "message": "slow down" } }
        });
        let error = provider_failure(&frame, "fallback");
        assert_eq!(error.code.as_deref(), Some("rate_limit_exceeded"));
        assert!(error.message.contains("slow down"));
    }
}
