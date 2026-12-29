//! Usage, billing and the finish reason of a Responses answer.

use serde_json::Value;

use crate::event::{Cost, Usage};
use crate::shared::{subtract_tokens, sum_tokens, total_tokens};
use crate::stream::native;

/// Token usage. The input and output totals include their cache, reasoning and write subsets,
/// which are split out here.
pub fn map_usage(usage: &Value, key: &str, frames: &[&Value]) -> Option<Usage> {
    usage.as_object()?;
    let mut raw = usage.clone();
    whole_numbers(&mut raw);
    let number = |value: Option<&Value>| value.and_then(Value::as_u64);
    let input = number(usage.get("input_tokens"));
    let output = number(usage.get("output_tokens"));
    let details = usage.get("input_tokens_details").filter(|d| d.is_object());
    let cached = number(details.and_then(|d| d.get("cached_tokens")));
    let cache_write = number(details.and_then(|d| d.get("cache_write_tokens")));
    let reasoning =
        number(usage.get("output_tokens_details").and_then(|d| d.get("reasoning_tokens")));
    Some(Usage {
        input_tokens: input,
        output_tokens: output,
        non_cached_input_tokens: subtract_tokens(input, sum_tokens(&[cached, cache_write])),
        cache_read_input_tokens: cached,
        cache_write_input_tokens: cache_write,
        reasoning_tokens: reasoning,
        total_tokens: total_tokens(input, output, number(usage.get("total_tokens"))),
        cost: reported_billing(usage, frames),
        native: Some(native(key, raw)),
        ..Usage::default()
    })
}

/// Whole numbers as JavaScript keeps them: a wire `3.0` is the same number as `3`.
pub fn whole_numbers(value: &mut Value) {
    match value {
        Value::Number(number) => {
            if let Some(float) = number.as_f64()
                && number.is_f64()
                && float.fract() == 0.0
                && float.abs() < 9.0e15
            {
                *value = Value::from(float as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(whole_numbers),
        Value::Object(fields) => fields.values_mut().for_each(whole_numbers),
        Value::Null | Value::Bool(_) | Value::String(_) => {}
    }
}

/// The USD the endpoint reported: `cost` on the usage, else GitHub Copilot's nano-AIU total on a frame.
fn reported_billing(usage: &Value, frames: &[&Value]) -> Option<Cost> {
    if let Some(usd) =
        usage.get("cost").and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some(Cost { usd, source: "provider" });
    }
    frames
        .iter()
        .find_map(|frame| frame.get("copilot_usage")?.get("total_nano_aiu")?.as_f64())
        .map(|nano| Cost { usd: nano / 100_000_000_000.0, source: "provider" })
}

/// The filter that blocked a response: GitHub Copilot's blocking rule when it names one, else the first flagged category.
pub fn content_filter_category(raw: Option<&Value>) -> Option<String> {
    let filters = raw?.as_array()?;
    let blocked: Vec<&Value> =
        filters.iter().filter(|f| f.get("blocked") == Some(&Value::Bool(true))).collect();
    let filter = blocked
        .iter()
        .find(|f| f.get("source_type").and_then(Value::as_str) == Some("completion"))
        .or(blocked.first())?;
    let rule = filter.get("content_filter_raw").and_then(Value::as_array).and_then(|rules| {
        rules.iter().find(|r| {
            r.get("action").and_then(Value::as_str) == Some("BLOCK")
                && r.get("result") == Some(&Value::Bool(true))
        })
    });
    if let Some(label) = rule.and_then(|r| r.get("label")).and_then(Value::as_str) {
        return Some(label.to_owned());
    }
    flagged_key(filter.get("content_filter_results")?)
}

/// The first key of a filter map whose entry is flagged: `filtered: true`, or any truthy value.
fn flagged_key(results: &Value) -> Option<String> {
    results.as_object()?.iter().find_map(|(name, value)| {
        let flagged = match value.get("filtered") {
            Some(filtered) => filtered == &Value::Bool(true),
            None => truthy(value),
        };
        flagged.then(|| name.clone())
    })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn whole_floats_become_integers_and_fractions_stay() {
        let mut value = json!({ "duration_seconds": 3.0, "rate": 0.5, "items": [2.0] });
        whole_numbers(&mut value);
        assert_eq!(value, json!({ "duration_seconds": 3, "rate": 0.5, "items": [2] }));
    }

    #[test]
    fn content_filter_prefers_the_completion_block_label() {
        let raw = json!([
            { "blocked": false, "source_type": "prompt", "content_filter_raw": [] },
            {
                "blocked": true,
                "source_type": "completion",
                "content_filter_raw": [{ "action": "BLOCK", "result": true, "label": "violence" }]
            }
        ]);
        assert_eq!(content_filter_category(Some(&raw)).as_deref(), Some("violence"));
    }

    #[test]
    fn content_filter_falls_back_to_the_first_flagged_category() {
        let raw = json!([{
            "blocked": true,
            "content_filter_results": { "hate": { "filtered": false }, "sexual": { "filtered": true } }
        }]);
        assert_eq!(content_filter_category(Some(&raw)).as_deref(), Some("sexual"));
        assert_eq!(content_filter_category(None), None);
    }
}
