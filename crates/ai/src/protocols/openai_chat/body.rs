//! Builds the Chat Completions body from a prepared request.

use serde_json::{Map, Value, json};

use std::collections::HashMap;

use super::content::CacheBudget;
use super::conversation::Conversation;
use super::messages::{IdStyle, Lowering};
use super::options::{self, ChatOptions};
use crate::error::AiError;
use crate::protocols::freeform::{self, Custom};
use crate::types::{Request, ToolChoice, ToolDefinition, ToolEntry};

const RESERVED_REASONING_FIELDS: [&str; 4] = ["role", "content", "refusal", "tool_calls"];

pub fn body(request: &Request) -> Result<Value, AiError> {
    let model = &request.model;
    let compat = model.compatibility.clone().unwrap_or_default();
    if let Some(field) =
        compat.reasoning_field.as_deref().filter(|f| RESERVED_REASONING_FIELDS.contains(f))
    {
        return Err(AiError::invalid_request(format!(
            "OpenAI Chat reasoning field conflicts with reserved field {field}"
        )));
    }
    let provider = model.provider.as_str();
    let base = model.base_url.as_deref();
    let caps = model.capabilities.clone().unwrap_or_default();
    let id = model.id.to_ascii_lowercase();
    let mistral = ["mistral", "devstral", "codestral", "pixtral", "mixtral"]
        .iter()
        .any(|family| id.contains(family));
    let explicit = caps.explicit_cache().is_some();
    let markers = crate::prepare::places_cache_markers(request);
    let require_reasoning = compat.require_reasoning.unwrap_or(
        compat.reasoning_field.is_some()
            || provider == "deepseek"
            || base.is_some_and(|b| b.to_ascii_lowercase().contains("deepseek.com"))
            || id.contains("deepseek"),
    );
    let custom = freeform::from_request(request);
    let mut lowering = Lowering {
        custom: &custom,
        route: "OpenAI Chat",
        metadata_key: model.metadata_key(),
        budget: CacheBudget::new(explicit),
        ids: id_style(model.id.as_str(), provider, mistral),
        configured_field: compat.reasoning_field.as_deref(),
        require_reasoning,
        require_assistant_content: compat.require_assistant_content.unwrap_or(false),
    };
    let native_system = caps.system_updates == Some(true);
    let bridge_after_tool = compat.require_assistant_after_tool.unwrap_or(mistral);
    let messages = Conversation::build(request, &mut lowering, native_system, bridge_after_tool)?;

    let definitions: Vec<&ToolDefinition> =
        request.tools.iter().filter_map(ToolEntry::definition).collect();
    let has_active_tools = !definitions.is_empty();
    let has_history = has_tool_history(request);
    let strict = caps
        .tools
        .as_ref()
        .and_then(|t| t.strict)
        .unwrap_or_else(|| options::detect_supports_strict(provider, base));
    let mut out = Map::new();
    out.insert("model".to_owned(), json!(model.id));
    out.insert("messages".to_owned(), Value::Array(messages));
    if has_active_tools {
        let tools = definitions
            .iter()
            .map(|tool| lower_tool(tool, strict, custom.get(&tool.name), &mut lowering.budget))
            .collect();
        out.insert("tools".to_owned(), Value::Array(tools));
    } else if has_history {
        out.insert("tools".to_owned(), json!([]));
    }
    if let (true, Some(choice)) = (has_active_tools, request.tool_choice.as_ref()) {
        out.insert("tool_choice".to_owned(), lower_tool_choice(choice, &custom));
    }
    out.insert("stream".to_owned(), json!(true));
    if caps.stream_usage.unwrap_or(true) {
        out.insert("stream_options".to_owned(), json!({ "include_usage": true }));
    }
    let zai = compat
        .zai_tool_stream
        .unwrap_or_else(|| options::detect_zai_tool_stream(provider, base, &model.id));
    if zai && has_active_tools {
        out.insert("tool_stream".to_owned(), json!(true));
    }
    let max_field = compat
        .max_tokens_field
        .clone()
        .unwrap_or_else(|| options::detect_max_tokens_field(provider, base).to_owned());
    let generation = &request.generation;
    insert_number(&mut out, &max_field, generation.max_tokens.as_ref());
    insert_number(&mut out, "temperature", generation.temperature.as_ref());
    insert_number(&mut out, "top_p", generation.top_p.as_ref());
    insert_number(&mut out, "frequency_penalty", generation.frequency_penalty.as_ref());
    insert_number(&mut out, "presence_penalty", generation.presence_penalty.as_ref());
    insert_number(&mut out, "seed", generation.seed.as_ref());
    if let Some(stop) = &generation.stop {
        out.insert("stop".to_owned(), json!(stop));
    }
    lower_options(
        request,
        &mut out,
        &caps,
        options::detect_supports_store(provider, base),
        has_active_tools,
        markers,
    );
    Ok(Value::Object(out))
}

fn id_style(model_id: &str, provider: &str, mistral: bool) -> IdStyle {
    let lower = model_id.to_ascii_lowercase();
    if mistral {
        IdStyle::Mistral
    } else if lower.contains("claude") {
        IdStyle::Claude
    } else if provider == "openai" || provider == "azure" || lower.starts_with("openai/") {
        IdStyle::Truncate40
    } else {
        IdStyle::Identity
    }
}

/// Compatible hosts that lack a tool history still need an explicit `tools` array.
fn has_tool_history(request: &Request) -> bool {
    request.messages.iter().any(|m| {
        m.role == crate::types::Role::Tool
            || (m.role == crate::types::Role::Assistant
                && m.content.iter().any(|p| matches!(p, crate::types::Part::ToolCall(_))))
    })
}

fn insert_number(out: &mut Map<String, Value>, key: &str, value: Option<&serde_json::Number>) {
    if let Some(number) = value {
        out.insert(key.to_owned(), Value::Number(number.clone()));
    }
}

fn lower_tool(
    tool: &ToolDefinition,
    strict: bool,
    custom: Option<&Custom>,
    budget: &mut CacheBudget,
) -> Value {
    if let Some(custom) = custom {
        return lower_custom_tool(tool, custom, budget);
    }
    let mut function = json!({
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.input_schema,
    });
    if strict {
        function["strict"] = json!(false);
    }
    let mut value = json!({ "type": "function", "function": function });
    if let Some(control) = budget.control(tool.cache.as_ref()) {
        value["cache_control"] = control;
    }
    value
}

/// A freeform tool as a Chat custom tool, with its grammar when it has one.
fn lower_custom_tool(tool: &ToolDefinition, custom: &Custom, budget: &mut CacheBudget) -> Value {
    let format = match freeform::grammar(custom) {
        Some((syntax, definition)) => {
            json!({ "type": "grammar", "grammar": { "syntax": syntax, "definition": definition } })
        }
        None => json!({ "type": "text" }),
    };
    let mut value = json!({
        "type": "custom",
        "custom": {
            "name": tool.name,
            "description": freeform::description(tool, custom),
            "format": format,
        },
    });
    if let Some(control) = budget.control(tool.cache.as_ref()) {
        value["cache_control"] = control;
    }
    value
}

fn lower_tool_choice(choice: &ToolChoice, custom: &HashMap<String, Custom>) -> Value {
    match choice {
        ToolChoice::Auto { .. } => json!("auto"),
        ToolChoice::None { .. } => json!("none"),
        ToolChoice::Required { .. } => json!("required"),
        ToolChoice::Tool { name, .. } if custom.contains_key(name) => {
            json!({ "type": "custom", "custom": { "name": name } })
        }
        ToolChoice::Tool { name, .. } => {
            json!({ "type": "function", "function": { "name": name } })
        }
    }
}

/// Options that the request and model configure: store, cache key and lifetime, reasoning and tiers.
fn lower_options(
    request: &Request,
    out: &mut Map<String, Value>,
    caps: &crate::types::Capabilities,
    supports_store: bool,
    has_active_tools: bool,
    markers: bool,
) {
    let chat = ChatOptions::from_request(request);
    if supports_store {
        out.insert("store".to_owned(), json!(chat.store.unwrap_or(false)));
    }
    let affinity = (caps.accepts_affinity() == Some(true))
        .then(|| crate::shared::prompt_cache_key(request))
        .flatten();
    if let Some(key) = affinity {
        out.insert("prompt_cache_key".to_owned(), json!(key));
    }
    if !markers {
        insert_ttl(out, request.cache.as_ref().and_then(|c| c.ttl()));
    }
    insert_some(out, "reasoning_effort", chat.reasoning_effort.as_deref());
    insert_some(out, "verbosity", chat.text_verbosity.as_deref());
    insert_some(out, "service_tier", chat.service_tier.as_deref());
    let parallel = has_active_tools.then(|| parallel_tool_calls(request, &chat)).flatten();
    if let Some(parallel) = parallel {
        out.insert("parallel_tool_calls".to_owned(), json!(parallel));
    }
    if let Some(metadata) = &chat.metadata {
        out.insert("metadata".to_owned(), Value::Object(metadata.clone()));
    }
    insert_some(out, "safety_identifier", chat.safety_identifier.as_deref());
}

/// The OpenAI cache lifetime: `24h` is the retention field; other lifetimes go in `prompt_cache_options`.
fn insert_ttl(out: &mut Map<String, Value>, ttl: Option<&str>) {
    match ttl {
        Some("24h") => {
            out.insert("prompt_cache_retention".to_owned(), json!("24h"));
        }
        Some(other) => {
            out.insert("prompt_cache_options".to_owned(), json!({ "ttl": other }));
        }
        None => {}
    }
}

fn insert_some(out: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        out.insert(key.to_owned(), json!(value));
    }
}

/// The configured flag wins; otherwise the tool choice's disable flag, read inversely.
fn parallel_tool_calls(request: &Request, chat: &ChatOptions) -> Option<bool> {
    chat.parallel_tool_calls.or_else(|| {
        request
            .tool_choice
            .as_ref()
            .and_then(ToolChoice::disable_parallel_tool_use)
            .map(|disabled| !disabled)
    })
}
