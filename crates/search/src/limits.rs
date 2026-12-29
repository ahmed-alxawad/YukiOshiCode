//! Embedding request limits per provider and model. The numbers come from the provider documentation.
//! Only the text sent for embedding is cut; the stored chunk is never shortened.

use crate::types::ProviderName;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProviderLimits {
    /// Total estimated tokens allowed in one embedding request.
    pub max_tokens_per_batch: f64,
    /// Estimated tokens allowed for one text; longer texts are truncated for embedding only.
    pub max_tokens_per_item: f64,
}

const UNLIMITED: f64 = f64::INFINITY;
const NO_LIMITS: ProviderLimits =
    ProviderLimits { max_tokens_per_batch: UNLIMITED, max_tokens_per_item: UNLIMITED };

pub const BATCH_SIZE_MIN: u64 = 10;
pub const BATCH_SIZE_MAX: u64 = 200;
pub const RETRY_MIN: u64 = 1;
pub const RETRY_MAX: u64 = 10;

pub fn limits_for(provider: Option<ProviderName>) -> ProviderLimits {
    match provider {
        Some(ProviderName::Openai) => {
            ProviderLimits { max_tokens_per_batch: 100_000.0, max_tokens_per_item: 8191.0 }
        }
        Some(ProviderName::Gemini) => {
            ProviderLimits { max_tokens_per_batch: UNLIMITED, max_tokens_per_item: 2048.0 }
        }
        _ => NO_LIMITS,
    }
}

/// Rough token count: providers tokenise code at about three characters per token, and rounding up keeps the estimate safe.
/// Counts UTF-16 code units, as JavaScript string length does.
pub fn estimate_tokens(text: &str) -> usize {
    text.encode_utf16().count().div_ceil(3)
}

/// Cuts text so its estimated token count fits the limit. The cut never splits a character, so the result may be
/// a few code units shorter than the TypeScript cut when a surrogate pair sits on the boundary.
pub fn truncate_for_embedding(text: &str, max_tokens: f64) -> &str {
    if (estimate_tokens(text) as f64) <= max_tokens {
        return text;
    }
    let keep = (max_tokens * 3.0).floor().max(0.0) as usize;
    let mut units = 0usize;
    for (index, c) in text.char_indices() {
        if units + c.len_utf16() > keep {
            return &text[..index];
        }
        units += c.len_utf16();
    }
    text
}

pub fn clamp_batch_size(value: i64) -> u64 {
    value.clamp(BATCH_SIZE_MIN as i64, BATCH_SIZE_MAX as i64) as u64
}

pub fn clamp_retries(value: i64) -> u64 {
    value.clamp(RETRY_MIN as i64, RETRY_MAX as i64) as u64
}

/// Default similarity cut-off per model, used when the caller gives no minimum score.
pub fn default_min_score(model: &str) -> f64 {
    let name = model.to_lowercase();
    if name.contains("codestral") || name.contains("nomic-embed") {
        0.3
    } else if name.contains("gemini") {
        0.35
    } else {
        0.4
    }
}
