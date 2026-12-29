//! Provider quirks and native options of the Chat Completions body.

use serde_json::Value;

use crate::types::{JsonObject, Request};

/// The fields of `native` this protocol sends; malformed values are dropped one by one.
#[derive(Debug, Default)]
pub struct ChatOptions {
    pub store: Option<bool>,
    pub metadata: Option<JsonObject>,
    pub safety_identifier: Option<String>,
    pub reasoning_effort: Option<String>,
    pub text_verbosity: Option<String>,
    pub service_tier: Option<String>,
    pub parallel_tool_calls: Option<bool>,
}

impl ChatOptions {
    pub fn from_request(request: &Request) -> Self {
        let native = request.native.as_ref();
        let get = |key: &str| native.and_then(|n| n.get(key));
        Self {
            store: get("store").and_then(Value::as_bool),
            metadata: get("metadata").and_then(string_map),
            safety_identifier: non_empty_string(get("safetyIdentifier")),
            reasoning_effort: non_empty_string(get("reasoningEffort")),
            text_verbosity: non_empty_string(get("textVerbosity")),
            service_tier: non_empty_string(get("serviceTier")),
            parallel_tool_calls: get("parallelToolCalls").and_then(Value::as_bool),
        }
    }
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// A record whose values are all strings; any other value drops the whole record.
fn string_map(value: &Value) -> Option<JsonObject> {
    let object = value.as_object()?;
    object.values().all(Value::is_string).then(|| object.clone())
}

fn lowered(value: Option<&str>) -> String {
    value.unwrap_or_default().to_ascii_lowercase()
}

fn is_one_of(text: &str, names: &[&str]) -> bool {
    names.contains(&text)
}

/// Providers whose endpoint takes `max_tokens`; everyone else takes `max_completion_tokens`.
pub fn detect_max_tokens_field(provider: &str, base_url: Option<&str>) -> &'static str {
    let p = provider.to_ascii_lowercase();
    let url = lowered(base_url);
    let by_name = is_one_of(
        &p,
        &[
            "deepseek",
            "moonshotai",
            "togetherai",
            "zai",
            "zai-coding-plan",
            "zhipuai",
            "zhipuai-coding-plan",
            "nvidia",
            "cerebras",
            "chutes",
            "cloudflare-ai-gateway",
            "cloudflare-workers-ai",
        ],
    );
    let by_url = [
        "deepseek.com",
        "api.moonshot.ai",
        "api.together.",
        "api.z.ai",
        "open.bigmodel.cn",
        "integrate.api.nvidia.com",
        "cerebras.ai",
        "llm.chutes.ai",
        "gateway.ai.cloudflare.com",
        "api.cloudflare.com",
    ]
    .iter()
    .any(|host| url.contains(host));
    if by_name || by_url { "max_tokens" } else { "max_completion_tokens" }
}

/// Whether `store: false` goes in the body; strict APIs reject the field.
pub fn detect_supports_store(provider: &str, base_url: Option<&str>) -> bool {
    let p = provider.to_ascii_lowercase();
    let url = lowered(base_url);
    p == "openai"
        || p == "azure"
        || [
            "api.openai.com",
            ".openai.azure.com",
            ".cognitiveservices.azure.com",
            ".services.ai.azure.com",
        ]
        .iter()
        .any(|host| url.contains(host))
}

/// Whether tool definitions carry `strict: false`; some hosts reject the field.
pub fn detect_supports_strict(provider: &str, base_url: Option<&str>) -> bool {
    let p = provider.to_ascii_lowercase();
    let url = lowered(base_url);
    let moonshot = p == "moonshotai" || p == "moonshotai-cn" || url.contains("api.moonshot.");
    let together = p == "togetherai" || p == "together" || url.contains("api.together.");
    let gateway = p == "cloudflare-ai-gateway" || url.contains("gateway.ai.cloudflare.com");
    let nvidia = p == "nvidia" || url.contains("integrate.api.nvidia.com");
    !(moonshot || together || gateway || nvidia)
}

/// Z.AI streams tool input unless the model is one of the GLM-4.5 family.
pub fn detect_zai_tool_stream(provider: &str, base_url: Option<&str>, model_id: &str) -> bool {
    let p = provider.to_ascii_lowercase();
    let url = lowered(base_url);
    let is_zai = is_one_of(&p, &["zai", "zai-coding-plan", "zhipuai", "zhipuai-coding-plan"])
        || url.contains("api.z.ai")
        || url.contains("open.bigmodel.cn");
    if !is_zai {
        return false;
    }
    let id = model_id.to_ascii_lowercase();
    !is_one_of(&id, &["glm-4.5", "glm-4.5-air", "glm-4.5-flash", "glm-4.5v"])
}
