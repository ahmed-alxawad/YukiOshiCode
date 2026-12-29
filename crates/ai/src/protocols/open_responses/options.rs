//! The `native` options the Responses bodies read. A malformed option is dropped on its own,
//! so one bad value never discards the others.

use serde_json::Value;

use crate::types::{JsonObject, Request};

/// `allowedTools`: the named tools a request limits the model to.
#[derive(Debug, Clone, PartialEq)]
pub struct AllowedTools {
    pub tool_names: Vec<String>,
    /// `auto`, `none` or `required`; `auto` when the request does not say.
    pub mode: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    pub store: Option<bool>,
    pub metadata: Option<JsonObject>,
    pub safety_identifier: Option<String>,
    pub include_obfuscation: Option<bool>,
    pub top_logprobs: Option<i64>,
    pub reasoning_effort: Option<String>,
    pub reasoning_summary: Option<String>,
    pub include: Option<Vec<String>>,
    pub text_verbosity: Option<String>,
    pub service_tier: Option<String>,
    pub truncation: Option<String>,
    pub allowed_tools: Option<AllowedTools>,
    pub max_tool_calls: Option<i64>,
    pub parallel_tool_calls: Option<bool>,
}

/// Every option key the Responses protocols read from `native`.
pub const KEYS: [&str; 14] = [
    "store",
    "metadata",
    "safetyIdentifier",
    "streamOptions",
    "topLogprobs",
    "reasoningEffort",
    "reasoningSummary",
    "include",
    "textVerbosity",
    "serviceTier",
    "truncation",
    "allowedTools",
    "maxToolCalls",
    "parallelToolCalls",
];

/// Reads the options of a request, dropping each malformed value on its own.
pub fn resolve(request: &Request) -> Options {
    let native = request.native.as_ref();
    let get = |key: &str| native.and_then(|n| n.get(key));
    let include = get("include").and_then(as_strings).filter(|v| !v.is_empty());
    let allowed_tools =
        get("allowedTools").and_then(allowed_tools).filter(|a| !a.tool_names.is_empty());
    Options {
        store: get("store").and_then(Value::as_bool),
        metadata: get("metadata").and_then(string_map),
        safety_identifier: get("safetyIdentifier").and_then(Value::as_str).map(str::to_owned),
        include_obfuscation: get("streamOptions")
            .and_then(|s| s.get("includeObfuscation"))
            .and_then(Value::as_bool),
        top_logprobs: get("topLogprobs").and_then(Value::as_i64).filter(|v| (0..=20).contains(v)),
        reasoning_effort: get("reasoningEffort").and_then(Value::as_str).map(str::to_owned),
        reasoning_summary: get("reasoningSummary")
            .and_then(Value::as_str)
            .filter(|v| matches!(*v, "auto" | "concise" | "detailed"))
            .map(str::to_owned),
        include,
        text_verbosity: get("textVerbosity").and_then(Value::as_str).map(str::to_owned),
        service_tier: get("serviceTier").and_then(Value::as_str).map(str::to_owned),
        truncation: get("truncation")
            .and_then(Value::as_str)
            .filter(|v| matches!(*v, "auto" | "disabled"))
            .map(str::to_owned),
        allowed_tools,
        max_tool_calls: get("maxToolCalls").and_then(Value::as_i64),
        parallel_tool_calls: get("parallelToolCalls").and_then(Value::as_bool),
    }
}

fn as_strings(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|v| v.as_str().map(str::to_owned)).collect()
}

/// A map whose every value is a string; one other value drops the whole option.
fn string_map(value: &Value) -> Option<JsonObject> {
    let object = value.as_object()?;
    object.values().all(Value::is_string).then(|| object.clone())
}

fn allowed_tools(value: &Value) -> Option<AllowedTools> {
    let tool_names = as_strings(value.get("toolNames")?)?;
    let mode = match value.get("mode") {
        None | Some(Value::Null) => "auto".to_owned(),
        Some(Value::String(mode)) if matches!(mode.as_str(), "auto" | "none" | "required") => {
            mode.clone()
        }
        Some(_) => return None,
    };
    Some(AllowedTools { tool_names, mode })
}
