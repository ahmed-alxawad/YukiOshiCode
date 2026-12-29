//! Provider options Gemini reads from `native`. A malformed value is dropped, never fatal.

use serde_json::{Number, Value, json};

use crate::types::JsonObject;

#[derive(Debug, Default)]
pub struct Options {
    pub cached_content: Option<String>,
    pub safety_settings: Option<Vec<Value>>,
    pub service_tier: Option<String>,
    pub thinking: Option<Thinking>,
}

#[derive(Debug, Default)]
pub struct Thinking {
    pub budget: Option<Number>,
    pub include_thoughts: Option<bool>,
    pub level: Option<String>,
}

impl Options {
    pub fn from_native(native: Option<&JsonObject>) -> Self {
        let Some(native) = native else {
            return Self::default();
        };
        Self {
            cached_content: text(native.get("cachedContent")),
            safety_settings: safety_settings(native.get("safetySettings")),
            service_tier: text(native.get("serviceTier")),
            thinking: native.get("thinkingConfig").and_then(Value::as_object).map(thinking),
        }
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

fn thinking(config: &JsonObject) -> Thinking {
    Thinking {
        budget: config.get("thinkingBudget").and_then(Value::as_number).cloned(),
        include_thoughts: config.get("includeThoughts").and_then(Value::as_bool),
        level: text(config.get("thinkingLevel")),
    }
}

/// Each entry keeps its category and threshold only; one malformed entry drops the whole list.
fn safety_settings(value: Option<&Value>) -> Option<Vec<Value>> {
    value?
        .as_array()?
        .iter()
        .map(|entry| {
            let entry = entry.as_object()?;
            let category = entry.get("category")?.as_str()?;
            let threshold = entry.get("threshold")?.as_str()?;
            Some(json!({ "category": category, "threshold": threshold }))
        })
        .collect()
}
