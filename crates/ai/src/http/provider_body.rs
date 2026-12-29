//! Reads the error code and the human-readable message out of a provider's error body.
//!
//! Each layout the providers use is tried in the order the TypeScript decoder tries them.

use serde_json::{Map, Value};

type Object = Map<String, Value>;

/// The error codes a body carries, in the order they are listed, original case kept.
pub fn codes_in_text(body: &str) -> Vec<String> {
    serde_json::from_str::<Value>(body).map(|value| codes_in_value(&value)).unwrap_or_default()
}

/// The error codes of a parsed body: top-level, nested, AWS and Google detail reasons.
pub fn codes_in_value(value: &Value) -> Vec<String> {
    let Some(root) = error_root(value) else {
        return Vec::new();
    };
    let error = object_at(root, "error");
    let inner = error.and_then(|error| object_at(error, "innererror"));
    let metadata = error.and_then(|error| object_at(error, "metadata"));
    let response = object_at(root, "response");
    let response_error = response.and_then(|response| object_at(response, "error"));
    let exception = object_at(root, "exception");
    let mut codes = Vec::new();
    push_strings(&mut codes, [root.get("code"), root.get("error_type")]);
    push_aws(&mut codes, root.get("__type"));
    push_aws(&mut codes, root.get("code"));
    if let Some(error) = error {
        push_strings(
            &mut codes,
            [error.get("code"), error.get("type"), error.get("status"), error.get("error_type")],
        );
        push_detail_reasons(&mut codes, error.get("details"));
    }
    push_strings(
        &mut codes,
        [
            inner.and_then(|inner| inner.get("code")),
            metadata.and_then(|metadata| metadata.get("error_type")),
            response_error.and_then(|error| error.get("code")),
            response.and_then(|response| response.get("error_type")),
            exception.and_then(|exception| exception.get("type")),
        ],
    );
    codes
}

/// The root object of a body: the body itself, or the one element of a Google/Vertex array.
fn error_root(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(object) => Some(object),
        Value::Array(items) => match items.as_slice() {
            [Value::Object(item)] if object_at(item, "error").is_some() => Some(item),
            _ => None,
        },
        _ => None,
    }
}

fn object_at<'a>(object: &'a Object, key: &str) -> Option<&'a Object> {
    object.get(key).and_then(Value::as_object)
}

/// Adds the string values, skipping absent and non-string ones.
fn push_strings<'a>(codes: &mut Vec<String>, values: impl IntoIterator<Item = Option<&'a Value>>) {
    for value in values.into_iter().flatten() {
        if let Some(text) = value.as_str() {
            codes.push(text.to_owned());
        }
    }
}

/// `google.rpc.ErrorInfo` details carry their reason.
fn push_detail_reasons(codes: &mut Vec<String>, details: Option<&Value>) {
    let Some(items) = details.and_then(Value::as_array) else {
        return;
    };
    for detail in items {
        push_strings(codes, [detail.as_object().and_then(|object| object.get("reason"))]);
    }
}

fn push_aws(codes: &mut Vec<String>, value: Option<&Value>) {
    if let Some(text) = value.and_then(Value::as_str) {
        codes.push(aws_error_type(text));
    }
}

/// The shape name of an AWS modelled error: `ns#Name:uri` becomes `Name`.
pub fn aws_error_type(value: &str) -> String {
    let without_uri = value.split_once(':').map_or(value, |(name, _)| name);
    without_uri.split_once('#').map_or(without_uri, |(_, name)| name).to_owned()
}

/// The first code a failed response or error event reports: the body's first code, else AWS's
/// `x-amzn-errortype` header.
pub fn reported_code(body: Option<&str>, amz_error_type: Option<&str>) -> Option<String> {
    let mut codes = body.map(codes_in_text).unwrap_or_default();
    codes.extend(amz_error_type.map(aws_error_type));
    codes.into_iter().next()
}

/// The message a provider error body carries, from the first layout that has one.
pub fn message_in_text(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    message_in_value(&value)
}

fn message_in_value(value: &Value) -> Option<String> {
    match value {
        Value::Object(object) => message_in_object(object),
        Value::Array(items) => message_in_wrapped(items),
        _ => None,
    }
}

fn message_in_object(object: &Object) -> Option<String> {
    let nested = object_at(object, "error").and_then(|error| text_field(error, "message"));
    nested
        .or_else(|| text_field(object, "error"))
        .or_else(|| text_field(object, "message"))
        .or_else(|| text_field(object, "Message"))
        .or_else(|| text_field(object, "detail"))
        .or_else(|| first_error_message(object))
}

/// Google/Vertex streams wrap `{ "error": ... }` in a one-element array.
fn message_in_wrapped(items: &[Value]) -> Option<String> {
    match items {
        [Value::Object(item)] => {
            object_at(item, "error").and_then(|error| text_field(error, "message"))
        }
        _ => None,
    }
}

/// A string field that is not blank.
fn text_field(object: &Object, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| text.chars().any(|c| !c.is_whitespace()))
        .map(str::to_owned)
}

/// `errors: [{ message }, ...]`: every entry needs a message, and the first one is used.
fn first_error_message(object: &Object) -> Option<String> {
    let items = object.get("errors")?.as_array()?;
    let messages: Option<Vec<String>> = items
        .iter()
        .map(|item| item.as_object().and_then(|item| text_field(item, "message")))
        .collect();
    messages?.into_iter().next()
}

/// The code a gateway keeps as a `[code]` label: `Label: [code] message`. The label cannot hold a
/// colon or a line break, so the first colon must be the one before the bracket.
pub fn gateway_code(message: &str) -> Option<String> {
    let colon = message.find(':')?;
    let label = &message[..colon];
    if label.is_empty() || label.contains('\n') {
        return None;
    }
    let rest = message[colon..].strip_prefix(": [")?;
    let code = &rest[..rest.find(']')?];
    let valid = !code.is_empty()
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'));
    valid.then(|| code.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_aws_namespace_and_uri() {
        assert_eq!(aws_error_type("ThrottlingException:http://x/y"), "ThrottlingException");
        assert_eq!(
            aws_error_type("com.amazonaws.bedrock#ThrottlingException"),
            "ThrottlingException"
        );
    }

    #[test]
    fn reads_nested_and_detail_codes() {
        let body = r#"{"error":{"code":"a","details":[{"reason":"B"},3]}}"#;
        assert_eq!(codes_in_text(body), vec!["a", "B"]);
    }

    #[test]
    fn reads_the_message_of_a_wrapped_body() {
        assert_eq!(
            message_in_text(r#"[{"error":{"code":429,"message":"quota"}}]"#).as_deref(),
            Some("quota")
        );
        assert_eq!(message_in_text(r#"{"error":{"message":"  "}}"#), None);
    }
}
