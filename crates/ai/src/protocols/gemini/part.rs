//! One content part of a streamed candidate, read as the TypeScript union reads it: the first
//! variant whose fields all decode wins.

use serde_json::Value;

use super::frame::{Object, invalid};
use crate::error::AiError;

/// The keys that make a part one the stream looks at; other objects are skipped.
const KNOWN_KEYS: [&str; 4] = ["text", "inlineData", "functionCall", "functionResponse"];

pub enum Part {
    Text {
        text: String,
        thought: bool,
        signature: Option<String>,
    },
    Inline {
        mime_type: String,
        data: String,
        signature: Option<String>,
    },
    Call {
        id: Option<String>,
        name: String,
        args: Option<Value>,
        signature: Option<String>,
    },
    /// A file reference or a function response; the stream has no use for either.
    Ignored,
}

/// `None` for an object without any known key, which the stream skips.
pub fn decode(value: &Value, route: &str, data: &str) -> Result<Option<Part>, AiError> {
    let fail = || invalid(route, data);
    let object = value.as_object().ok_or_else(fail)?;
    if !KNOWN_KEYS.iter().any(|key| object.contains_key(*key)) {
        return Ok(None);
    }
    variant(object).map(Some).ok_or_else(fail)
}

fn variant(object: &Object) -> Option<Part> {
    text(object)
        .or_else(|| inline(object))
        .or_else(|| file_data(object))
        .or_else(|| call(object))
        .or_else(|| response(object))
}

fn text(object: &Object) -> Option<Part> {
    let text = object.get("text")?.as_str()?.to_owned();
    let thought = nullable_bool(object.get("thought"))?.unwrap_or(false);
    let signature = signature_of(object)?;
    Some(Part::Text { text, thought, signature })
}

fn inline(object: &Object) -> Option<Part> {
    let (mime_type, data) = media_fields(object.get("inlineData")?)?;
    let signature = signature_of(object)?;
    Some(Part::Inline { mime_type, data, signature })
}

fn file_data(object: &Object) -> Option<Part> {
    media_fields(object.get("fileData")?)?;
    Some(Part::Ignored)
}

fn call(object: &Object) -> Option<Part> {
    let call = object.get("functionCall")?.as_object()?;
    let id = nullable_string(call.get("id"))?;
    let name = call.get("name")?.as_str()?.to_owned();
    let args = call.get("args").cloned();
    let signature = signature_of(object)?;
    Some(Part::Call { id, name, args, signature })
}

fn response(object: &Object) -> Option<Part> {
    let response = object.get("functionResponse")?.as_object()?;
    if !matches!(response.get("id"), None | Some(Value::String(_))) {
        return None;
    }
    response.get("name")?.as_str()?;
    match response.get("parts") {
        None => {}
        Some(Value::Array(items)) => {
            for item in items {
                inline(item.as_object()?)?;
            }
        }
        Some(_) => return None,
    }
    Some(Part::Ignored)
}

/// The `mimeType` and `data` of a media object; both must be strings.
fn media_fields(value: &Value) -> Option<(String, String)> {
    let object = value.as_object()?;
    let mime_type = object.get("mimeType")?.as_str()?.to_owned();
    let data = object.get("data")?.as_str()?.to_owned();
    Some((mime_type, data))
}

/// The part's replay signature; an empty one counts as absent.
fn signature_of(object: &Object) -> Option<Option<String>> {
    Some(nullable_string(object.get("thoughtSignature"))?.filter(|s| !s.is_empty()))
}

/// `Some(None)` for absent or `null`, `None` when the value has the wrong type.
fn nullable_string(value: Option<&Value>) -> Option<Option<String>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text.clone())),
        Some(_) => None,
    }
}

fn nullable_bool(value: Option<&Value>) -> Option<Option<bool>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::Bool(flag)) => Some(Some(*flag)),
        Some(_) => None,
    }
}
