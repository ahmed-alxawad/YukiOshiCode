//! Token usage from a streamed chunk. Gemini's `candidatesTokenCount` leaves out thoughts, so
//! the output total adds them back; tool-use prompts count on top of the prompt.

use serde_json::Value;

use super::frame::Object;
use crate::event::{Cost, Usage};
use crate::shared::{subtract_tokens, sum_tokens, total_tokens};
use crate::stream::native;

/// The usage fields Gemini's own usage object carries, which the native metadata keeps.
const NATIVE_KEYS: [&str; 7] = [
    "promptTokenCount",
    "cachedContentTokenCount",
    "thoughtsTokenCount",
    "toolUsePromptTokenCount",
    "candidatesTokenCount",
    "totalTokenCount",
    "cost",
];

pub fn map_usage(raw: &Object, metadata_key: &str) -> Usage {
    let count = |key: &str| raw.get(key).and_then(Value::as_u64);
    let prompt = sum_tokens(&[count("promptTokenCount"), count("toolUsePromptTokenCount")]);
    let cached = count("cachedContentTokenCount");
    let thoughts = count("thoughtsTokenCount");
    let output =
        count("candidatesTokenCount").map(|visible| visible.saturating_add(thoughts.unwrap_or(0)));
    Usage {
        input_tokens: prompt,
        output_tokens: output,
        non_cached_input_tokens: subtract_tokens(prompt, cached),
        cache_read_input_tokens: cached,
        reasoning_tokens: thoughts,
        total_tokens: total_tokens(prompt, output, count("totalTokenCount")),
        cost: cost(raw),
        native: Some(native(metadata_key, Value::Object(native_fields(raw)))),
        ..Usage::default()
    }
}

/// The billed amount, when the endpoint reports a finite, non-negative one.
fn cost(raw: &Object) -> Option<Cost> {
    let usd = raw.get("cost").and_then(cost_value)?;
    Some(Cost { usd, source: "provider" })
}

fn cost_value(value: &Value) -> Option<f64> {
    value.as_f64().filter(|usd| usd.is_finite() && *usd >= 0.0)
}

/// The known fields as Gemini sent them; a malformed cost is left out.
fn native_fields(raw: &Object) -> Object {
    raw.iter()
        .filter(|(key, value)| {
            NATIVE_KEYS.contains(&key.as_str())
                && (key.as_str() != "cost" || cost_value(value).is_some())
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}
