//! Token usage of a Messages answer. Anthropic reports the uncached input count separately from
//! cache reads and writes; the inclusive input count is their sum.

use serde::Deserialize;
use serde_json::Value;

use crate::event::{Cost, Usage};
use crate::shared;
use crate::types::{JsonObject, Native};

use crate::stream::native;

const COST_SCALE: f64 = 100_000_000_000.0;

/// The usage fields of a message or a message delta. Unknown fields are kept in the raw value.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UsageFields {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub output_tokens_details: Option<ThinkingDetails>,
    pub iterations: Option<Vec<UsageFields>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ThinkingDetails {
    pub thinking_tokens: Option<u64>,
}

/// The usage of one answer part. `raw` is the endpoint's own object, kept as provider data.
/// `frame` is the frame that carried it, where Copilot reports its charge.
pub fn map(usage: &UsageFields, raw: &Value, key: &str, frame: Option<&Value>) -> Usage {
    let iterations: &[UsageFields] = match usage.iterations.as_deref() {
        Some(list) if !list.is_empty() => list,
        _ => std::slice::from_ref(usage),
    };
    let last = usage.iterations.as_deref().and_then(<[UsageFields]>::last);
    let non_cached = sum(iterations.iter().map(|item| item.input_tokens));
    let cache_read = sum(iterations.iter().map(|item| item.cache_read_input_tokens));
    let cache_write = sum(iterations.iter().map(|item| item.cache_creation_input_tokens));
    let input = shared::sum_tokens(&[non_cached, cache_read, cache_write]);
    let output = sum(iterations.iter().map(|item| item.output_tokens));
    let context = last
        .filter(|item| matches!(item.kind.as_deref(), Some("message" | "fallback_message")))
        .and_then(|item| {
            shared::sum_tokens(&[
                item.input_tokens,
                item.cache_read_input_tokens,
                item.cache_creation_input_tokens,
            ])
        });
    let reasoning = sum(iterations
        .iter()
        .map(|item| item.output_tokens_details.as_ref().and_then(|d| d.thinking_tokens)));
    Usage {
        input_tokens: input,
        output_tokens: output,
        context_tokens: context,
        non_cached_input_tokens: non_cached,
        cache_read_input_tokens: cache_read,
        cache_write_input_tokens: cache_write,
        reasoning_tokens: reasoning,
        total_tokens: shared::total_tokens(input, output, None),
        cost: reported_cost(raw, frame),
        native: Some(native(key, raw.clone())),
        ..Usage::default()
    }
}

fn sum(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    let values: Vec<Option<u64>> = values.collect();
    shared::sum_tokens(&values)
}

/// The cost the endpoint billed in its usage, or Copilot's charge on the frame, in USD.
fn reported_cost(raw: &Value, frame: Option<&Value>) -> Option<Cost> {
    let billed = raw.get("cost").and_then(Value::as_f64).filter(|cost| valid_amount(*cost));
    let copilot = frame
        .and_then(|frame| frame.get("copilot_usage"))
        .and_then(|usage| usage.get("total_nano_aiu"))
        .and_then(Value::as_f64)
        .filter(|nano| valid_amount(*nano))
        .map(|nano| nano / COST_SCALE);
    billed.or(copilot).map(|usd| Cost { usd, source: "provider" })
}

fn valid_amount(amount: f64) -> bool {
    amount.is_finite() && amount >= 0.0
}

/// Merges two usage reports of one answer: each field keeps the later value when it has one.
pub fn merge(left: Option<Usage>, right: Option<Usage>, key: &str) -> Option<Usage> {
    match (left, right) {
        (None, right) => right,
        (left, None) => left,
        (Some(left), Some(right)) => Some(merged(left, right, key)),
    }
}

fn merged(left: Usage, right: Usage, key: &str) -> Usage {
    let non_cached = right.non_cached_input_tokens.or(left.non_cached_input_tokens);
    let cache_read = right.cache_read_input_tokens.or(left.cache_read_input_tokens);
    let cache_write = right.cache_write_input_tokens.or(left.cache_write_input_tokens);
    let input = shared::sum_tokens(&[non_cached, cache_read, cache_write]);
    let output = right.output_tokens.or(left.output_tokens);
    Usage {
        input_tokens: input,
        output_tokens: output,
        context_tokens: right.context_tokens.or(left.context_tokens),
        non_cached_input_tokens: non_cached,
        cache_read_input_tokens: cache_read,
        cache_write_input_tokens: cache_write,
        reasoning_tokens: right.reasoning_tokens.or(left.reasoning_tokens),
        total_tokens: shared::total_tokens(input, output, None),
        cost: right.cost.or(left.cost),
        native: Some(native(key, merged_native(&left.native, &right.native, key))),
        ..Usage::default()
    }
}

/// The provider's usage objects, merged field by field with the later one winning.
fn merged_native(left: &Option<Native>, right: &Option<Native>, key: &str) -> Value {
    let mut merged = JsonObject::new();
    for source in [left, right].into_iter().flatten() {
        if let Some(Value::Object(fields)) = source.get(key) {
            shared::merge_objects(&mut merged, fields.clone());
        }
    }
    Value::Object(merged)
}
