//! Small rules several protocols share.

use serde_json::Value;

use crate::error::AiError;
use crate::types::{JsonObject, Request, ToolResult, ToolResultPart};

/// Deep-merges `over` into `base`: objects merge key by key, anything else replaces.
pub fn merge_json(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => merge_objects(base, over),
        (base, over) => *base = over,
    }
}

pub fn merge_objects(base: &mut JsonObject, over: JsonObject) {
    for (key, value) in over {
        match base.get_mut(&key) {
            Some(current) if current.is_object() && value.is_object() => merge_json(current, value),
            _ => {
                base.insert(key, value);
            }
        }
    }
}

/// The provider's total when it sends one, else input plus output if either is known.
pub fn total_tokens(input: Option<u64>, output: Option<u64>, total: Option<u64>) -> Option<u64> {
    total.or_else(|| sum_tokens(&[input, output]))
}

/// `total - part`, never below zero; unknown totals stay unknown.
pub fn subtract_tokens(total: Option<u64>, part: Option<u64>) -> Option<u64> {
    total.map(|total| total.saturating_sub(part.unwrap_or(0)))
}

/// The sum of the known counts; `None` when none is known.
pub fn sum_tokens(values: &[Option<u64>]) -> Option<u64> {
    values.iter().flatten().copied().reduce(|a, b| a.saturating_add(b))
}

pub fn join_text<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut joined = String::new();
    for (index, text) in texts.into_iter().enumerate() {
        if index > 0 {
            joined.push('\n');
        }
        joined.push_str(text);
    }
    joined
}

/// A mid-conversation system message for protocols without that role: visible, escaped user
/// text that cannot close its own wrapper.
pub fn wrap_system_update(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!("<system-update>\n{escaped}\n</system-update>")
}

/// A value the way JavaScript's `String(value)` writes it.
pub fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
        other => other.to_string(),
    }
}

/// The one string a text-only tool result is sent as. Do not use it for `content` results
/// that carry files.
pub fn tool_result_text(part: &ToolResultPart) -> String {
    match &part.result {
        ToolResult::Text(value) => js_string(value),
        ToolResult::Error(value @ (Value::Object(_) | Value::Array(_))) => value.to_string(),
        ToolResult::Error(value) => js_string(value),
        ToolResult::Json(value) => value.to_string(),
        ToolResult::Content(items) => serde_json::to_string(items).unwrap_or_default(),
    }
}

const PROMPT_CACHE_KEY_MAX: usize = 64;

/// The body-level prompt cache key, unless caching is off or the model refuses it.
pub fn prompt_cache_key(request: &Request) -> Option<&str> {
    let refused = request.model.capabilities.as_ref().is_some_and(|c| {
        c.cache == Some(Value::Bool(false)) || c.accepts_affinity() == Some(false)
    });
    if refused || request.cache.as_ref().is_some_and(|c| c.is_none()) {
        return None;
    }
    let key = request.affinity.as_deref()?;
    let end = key.char_indices().nth(PROMPT_CACHE_KEY_MAX).map_or(key.len(), |(at, _)| at);
    Some(&key[..end])
}

/// Caps a thinking budget at half the output limit, so the answer keeps room.
pub fn fit_thinking_budget(budget: i64, max_tokens: Option<u64>, minimum: i64) -> i64 {
    match max_tokens.and_then(|max| i64::try_from(max).ok()) {
        Some(max) if budget.saturating_mul(2) > max => minimum.max(max / 2),
        _ => budget,
    }
}

/// The error for a part a protocol cannot send in that role.
pub fn unsupported_content(route: &str, role: &str, types: &[&str]) -> AiError {
    let list = match types {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    };
    AiError::invalid_request(format!("{route} {role} messages only support {list} content for now"))
}

/// `data:<type>;base64,<data>`.
pub fn data_url(media_type: &str, base64: &str) -> String {
    format!("data:{media_type};base64,{base64}")
}
