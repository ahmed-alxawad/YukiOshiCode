//! Token usage and reported billing from a Chat stream frame.

use serde_json::Value;

use crate::event::{Cost, Usage};
use crate::shared::{subtract_tokens, sum_tokens, total_tokens};
use crate::stream::native;

/// Usage from the object a frame carries. Input and output are the inclusive totals; cache and
/// reasoning are subsets of them, as the TypeScript lowering derives them.
pub fn map_usage(raw: &Value, provider: &str, frame: &Value) -> Option<Usage> {
    raw.as_object()?;
    let field = |key: &str| raw.get(key).and_then(Value::as_u64);
    let nested =
        |outer: &str, key: &str| raw.get(outer).and_then(|o| o.get(key)).and_then(Value::as_u64);
    let input = field("prompt_tokens");
    let completion = field("completion_tokens");
    let cached = nested("prompt_tokens_details", "cached_tokens")
        .or_else(|| field("prompt_cache_hit_tokens"))
        .or_else(|| field("cached_tokens"))
        .or_else(|| field("cache_read_input_tokens"));
    let cache_write = nested("prompt_tokens_details", "cache_write_tokens")
        .or_else(|| field("cache_created_input_tokens"));
    let reasoning = nested("completion_tokens_details", "reasoning_tokens")
        .or_else(|| field("reasoning_tokens"));
    let total = field("total_tokens");
    // Some hosts count reasoning beside completion tokens; the total says which way it is.
    let output = match (completion, reasoning) {
        (Some(c), Some(r)) if total == sum_tokens(&[input, Some(c), Some(r)]) => {
            Some(c.saturating_add(r))
        }
        _ => completion,
    };
    let non_cached = subtract_tokens(input, sum_tokens(&[cached, cache_write]));
    Some(Usage {
        input_tokens: input,
        output_tokens: output,
        non_cached_input_tokens: non_cached,
        cache_read_input_tokens: cached,
        cache_write_input_tokens: cache_write,
        reasoning_tokens: reasoning,
        total_tokens: total_tokens(input, output, total),
        cost: reported_billing(raw, frame),
        native: Some(native(provider, raw.clone())),
        ..Usage::default()
    })
}

/// The USD the endpoint billed: `cost` on the usage, else GitHub Copilot's `total_nano_aiu` on the frame.
fn reported_billing(raw: &Value, frame: &Value) -> Option<Cost> {
    if let Some(usd) =
        raw.get("cost").and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some(Cost { usd, source: "provider" });
    }
    let nano = frame
        .get("copilot_usage")
        .and_then(|c| c.get("total_nano_aiu"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    Some(Cost { usd: nano / 100_000_000_000.0, source: "provider" })
}
