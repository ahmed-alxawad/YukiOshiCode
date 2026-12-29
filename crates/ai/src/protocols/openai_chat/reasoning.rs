//! Reasoning details: validated, merged while streaming and replayed without stream-only fields.

use serde_json::{Map, Value};

pub type Detail = Map<String, Value>;

/// Whether a detail is one of the shapes this protocol knows (OpenRouter's `reasoning.*` and Kimi's bare ones).
pub fn is_known(detail: &Value) -> bool {
    let Some(object) = detail.as_object() else {
        return false;
    };
    let text = |key: &str| object.get(key).is_none_or(Value::is_string);
    let number = |key: &str| object.get(key).is_none_or(Value::is_number);
    match object.get("type").and_then(Value::as_str) {
        Some("reasoning.text") => text("text") && identity_ok(object),
        Some("reasoning.summary") => text("summary") && identity_ok(object),
        Some("reasoning.encrypted") => {
            object.get("data").is_some_and(Value::is_string) && identity_ok(object)
        }
        Some("summary") => object.get("summary").is_some_and(Value::is_string) && number("index"),
        Some("encrypted") => {
            object.get("encrypted").is_some_and(Value::is_string) && number("index")
        }
        _ => false,
    }
}

/// The identity fields OpenRouter attaches to its details; null is allowed for id and signature.
fn identity_ok(object: &Detail) -> bool {
    let nullable_string = |key: &str| object.get(key).is_none_or(|v| v.is_string() || v.is_null());
    nullable_string("id")
        && nullable_string("signature")
        && object.get("format").is_none_or(Value::is_string)
        && object.get("index").is_none_or(Value::is_number)
}

/// The detail as it goes back to the provider: Kimi's stream-only `index` is dropped.
pub fn replay(detail: &Detail) -> Value {
    match detail.get("type").and_then(Value::as_str) {
        Some("summary") => keep_fields(detail, &["type", "summary"]),
        Some("encrypted") => keep_fields(detail, &["type", "encrypted"]),
        _ => Value::Object(detail.clone()),
    }
}

fn keep_fields(detail: &Detail, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|key| detail.get(*key).map(|v| ((*key).to_owned(), v.clone())))
            .collect(),
    )
}

pub fn is_kimi(detail: &Detail) -> bool {
    matches!(detail.get("type").and_then(Value::as_str), Some("summary" | "encrypted"))
}

/// The display text a list of details carries; Kimi's summary only when no scalar text streams.
pub fn display_text(details: &[Detail], hide_kimi_summary: bool) -> Option<String> {
    let mut text = String::new();
    let mut any = false;
    for detail in details {
        let piece = match detail.get("type").and_then(Value::as_str) {
            Some("reasoning.text") => detail.get("text").and_then(Value::as_str),
            Some("reasoning.summary") => detail.get("summary").and_then(Value::as_str),
            Some("summary") if !hide_kimi_summary => detail.get("summary").and_then(Value::as_str),
            _ => None,
        };
        if let Some(piece) = piece.filter(|p| !p.is_empty()) {
            text.push_str(piece);
            any = true;
        }
    }
    any.then_some(text)
}

/// Appends a streamed detail, merging it into the previous one when both are the same kind.
pub fn append(result: &mut Vec<Detail>, detail: Detail) {
    let merged = result.last().and_then(|previous| merge(previous, &detail));
    match (merged, result.last_mut()) {
        (Some(merged), Some(previous)) => *previous = merged,
        _ => result.push(detail),
    }
}

fn merge(previous: &Detail, detail: &Detail) -> Option<Detail> {
    if conflicting(previous, detail) {
        return None;
    }
    let kind = previous.get("type")?.as_str()?;
    if detail.get("type")?.as_str()? != kind {
        return None;
    }
    let (field, joined) = match kind {
        "reasoning.text" => ("text", concat(previous, detail, "text")),
        "reasoning.summary" => ("summary", concat(previous, detail, "summary")),
        "summary" => ("summary", concat(previous, detail, "summary")),
        _ => return None,
    };
    let mut merged = previous.clone();
    for (key, value) in detail {
        merged.insert(key.clone(), value.clone());
    }
    merged.insert(field.to_owned(), Value::String(joined));
    adopt_identity(&mut merged, previous, detail);
    Some(merged)
}

fn concat(previous: &Detail, detail: &Detail, key: &str) -> String {
    let text = |d: &Detail| d.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    format!("{}{}", text(previous), text(detail))
}

/// The first non-empty signature and format win.
fn adopt_identity(merged: &mut Detail, previous: &Detail, detail: &Detail) {
    for key in ["signature", "format"] {
        let first = [previous.get(key), detail.get(key)]
            .into_iter()
            .flatten()
            .find(|v| v.as_str().is_some_and(|s| !s.is_empty()));
        match first {
            Some(value) => {
                merged.insert(key.to_owned(), value.clone());
            }
            None => {
                if let Some(value) = previous.get(key).or(detail.get(key)) {
                    merged.insert(key.to_owned(), value.clone());
                }
            }
        }
    }
}

/// Two details that name different ids, indexes or formats, or different signatures, never merge.
fn conflicting(previous: &Detail, current: &Detail) -> bool {
    let differs = |key: &str| match (previous.get(key), current.get(key)) {
        (Some(a), Some(b)) if !a.is_null() && !b.is_null() => a != b,
        _ => false,
    };
    let signatures = match (
        previous.get("signature").and_then(Value::as_str),
        current.get("signature").and_then(Value::as_str),
    ) {
        (Some(a), Some(b)) => !a.is_empty() && !b.is_empty() && a != b,
        _ => false,
    };
    differs("id") || differs("index") || differs("format") || signatures
}
