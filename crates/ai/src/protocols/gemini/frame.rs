//! One streamed `generateContent` chunk, checked the way the TypeScript schema checks it.
//! An explicit `null` counts as absent where the schema allows `null`; any other wrong type
//! fails the frame.

use serde_json::{Map, Value};

use crate::error::AiError;
use crate::http::provider_body::reported_code;

pub type Object = Map<String, Value>;

const USAGE_COUNTS: [&str; 6] = [
    "promptTokenCount",
    "cachedContentTokenCount",
    "toolUsePromptTokenCount",
    "candidatesTokenCount",
    "thoughtsTokenCount",
    "totalTokenCount",
];

pub struct Frame {
    pub error: Option<Object>,
    /// The first candidate; the others are checked but not read.
    pub candidate: Option<Candidate>,
    pub prompt_feedback: Option<Object>,
    pub usage: Option<Object>,
}

pub struct Candidate {
    pub finish_reason: Option<String>,
    /// The parts of the candidate's content; `None` when the candidate has no content.
    pub parts: Option<Vec<Value>>,
}

/// The error for a frame or part Gemini sent that does not decode.
pub fn invalid(route: &str, data: &str) -> AiError {
    AiError::invalid_output(format!("Invalid {route} stream event"), Some(data))
        .with_code(reported_code(Some(data), None))
}

pub fn parse(data: &str, route: &str) -> Result<Frame, AiError> {
    let fail = || invalid(route, data);
    let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(data) else {
        return Err(fail());
    };
    let error = match root.remove("error") {
        None => None,
        Some(Value::Object(error)) => Some(error),
        Some(_) => return Err(fail()),
    };
    let candidates = optional_array(root.remove("candidates")).ok_or_else(fail)?;
    let parsed = candidates
        .into_iter()
        .map(candidate)
        .collect::<Option<Vec<Candidate>>>()
        .ok_or_else(fail)?;
    let first = parsed.into_iter().next();
    let prompt_feedback = match take_present(root.remove("promptFeedback")) {
        None => None,
        Some(Value::Object(feedback)) if feedback_is_valid(&feedback) => Some(feedback),
        Some(_) => return Err(fail()),
    };
    let usage = match take_present(root.remove("usageMetadata")) {
        None => None,
        Some(Value::Object(usage)) if usage_is_valid(&usage) => Some(usage),
        Some(_) => return Err(fail()),
    };
    Ok(Frame { error, candidate: first, prompt_feedback, usage })
}

fn candidate(value: Value) -> Option<Candidate> {
    let Value::Object(mut object) = value else {
        return None;
    };
    if !is_nullable_string(object.get("finishReason")) {
        return None;
    }
    let finish_reason = object.get("finishReason").and_then(Value::as_str).map(str::to_owned);
    let parts = match take_present(object.remove("content")) {
        None => None,
        Some(Value::Object(mut content)) => {
            check_role(content.get("role"))?;
            Some(owned_parts(content.remove("parts"))?)
        }
        Some(_) => return None,
    };
    Some(Candidate { finish_reason, parts })
}

fn check_role(role: Option<&Value>) -> Option<()> {
    match role {
        None | Some(Value::Null) => Some(()),
        Some(Value::String(role)) if role == "user" || role == "model" => Some(()),
        Some(_) => None,
    }
}

fn owned_parts(parts: Option<Value>) -> Option<Vec<Value>> {
    match take_present(parts) {
        None => Some(Vec::new()),
        Some(Value::Array(parts)) => Some(parts),
        Some(_) => None,
    }
}

fn feedback_is_valid(feedback: &Object) -> bool {
    is_nullable_string(feedback.get("blockReason"))
        && is_nullable_string(feedback.get("blockReasonMessage"))
}

fn usage_is_valid(usage: &Object) -> bool {
    USAGE_COUNTS.iter().all(|key| is_nullable_number(usage.get(*key)))
}

fn optional_array(value: Option<Value>) -> Option<Vec<Value>> {
    match take_present(value) {
        None => Some(Vec::new()),
        Some(Value::Array(items)) => Some(items),
        Some(_) => None,
    }
}

/// The value unless it is absent or an explicit `null`.
fn take_present(value: Option<Value>) -> Option<Value> {
    value.filter(|value| !value.is_null())
}

fn is_nullable_string(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null | Value::String(_)))
}

fn is_nullable_number(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null)) || value.is_some_and(Value::is_number)
}
