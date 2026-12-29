//! Builds the Messages request body from a prepared request.

use serde_json::{Value, json};

use crate::error::AiError;
use crate::shared;
use crate::types::{JsonObject, Request, ToolEntry};

use super::blocks::{self, obj};
use super::messages;
use super::model;
use super::options;

const DEFAULT_MAX_TOKENS: u64 = 32_000;
const MIN_THINKING_BUDGET: i64 = 1_024;

pub fn build(request: &Request) -> Result<Value, AiError> {
    let options = options::parse(request.native.as_ref())?;
    let max_tokens = request.generation.max_tokens_u64().unwrap_or(DEFAULT_MAX_TOKENS);
    let plan = messages::plan(request, options.effort.clone());
    let definitions = definitions(request);
    let declared = !definitions.is_empty() || adds_tools(request);

    let mut body = JsonObject::new();
    body.insert("model".to_owned(), json!(request.model.id));
    if let Some(system) = system(request) {
        body.insert("system".to_owned(), system);
    }
    body.insert("messages".to_owned(), Value::Array(messages::lower(request, &plan.messages)?));
    if let Some(choice) = request.tool_choice.as_ref().filter(|_| declared) {
        body.insert("tool_choice".to_owned(), blocks::tool_choice(choice));
    }
    if !definitions.is_empty() {
        body.insert("tools".to_owned(), Value::Array(definitions));
    }
    body.insert("stream".to_owned(), json!(true));
    body.insert("max_tokens".to_owned(), json!(max_tokens));
    generation(request, &mut body);
    if let Some(thinking) = thinking(request, options.thinking, max_tokens) {
        body.insert("thinking".to_owned(), thinking);
    }
    if let Some(config) = output_config(plan.effort, options.output_format) {
        body.insert("output_config".to_owned(), config);
    }
    body.extend(options.passthrough);
    if let Some(management) = options.context_management {
        body.insert("context_management".to_owned(), management);
    }
    Ok(Value::Object(body))
}

/// Flat tool definitions. Namespaces were flattened before the body is built.
fn definitions(request: &Request) -> Vec<Value> {
    request.tools.iter().filter_map(ToolEntry::definition).map(blocks::tool).collect()
}

/// Whether a mid-conversation update adds a tool, so the request declares some.
fn adds_tools(request: &Request) -> bool {
    request
        .messages
        .iter()
        .any(|message| message.tools.as_ref().is_some_and(|changes| !changes.add.is_empty()))
}

/// The system prompt as text blocks, empty parts left out.
fn system(request: &Request) -> Option<Value> {
    let parts: Vec<Value> = request
        .system
        .iter()
        .filter(|part| !part.text.is_empty())
        .map(|part| blocks::text_block(&part.text, part.cache.as_ref()))
        .collect();
    (!parts.is_empty()).then_some(Value::Array(parts))
}

fn generation(request: &Request, body: &mut JsonObject) {
    let generation = &request.generation;
    let numbers = [
        ("temperature", &generation.temperature),
        ("top_p", &generation.top_p),
        ("top_k", &generation.top_k),
    ];
    for (key, number) in numbers {
        if let Some(number) = number {
            body.insert(key.to_owned(), Value::Number(number.clone()));
        }
    }
    if let Some(stop) = &generation.stop {
        body.insert("stop_sequences".to_owned(), json!(stop));
    }
}

/// Thinking with its budget kept under half the output limit, and block binding on the
/// models that take it.
fn thinking(request: &Request, configured: Option<Value>, max_tokens: u64) -> Option<Value> {
    let fitted = configured.map(|thinking| fit_thinking(thinking, max_tokens));
    bind_thinking_default(request, fitted)
}

fn fit_thinking(mut thinking: Value, max_tokens: u64) -> Value {
    let budget = thinking.get("budget_tokens").and_then(Value::as_i64);
    let is_enabled = thinking.get("type").and_then(Value::as_str) == Some("enabled");
    if let (true, Some(budget), Some(object)) = (is_enabled, budget, thinking.as_object_mut()) {
        let fitted = shared::fit_thinking_budget(budget, Some(max_tokens), MIN_THINKING_BUDGET);
        object.insert("budget_tokens".to_owned(), json!(fitted));
    }
    thinking
}

/// A thinking block the prefix may not change is dropped on mismatch, unless the caller
/// chose the behaviour.
fn bind_thinking_default(request: &Request, thinking: Option<Value>) -> Option<Value> {
    if model::thinking_is_off(thinking.as_ref())
        || !model::supports_thinking_binding(&request.model)
    {
        return thinking;
    }
    let mut thinking = thinking.unwrap_or_else(|| json!({ "type": "adaptive" }));
    let mut binding = obj([("prefix_mismatch_behavior", json!("drop_block"))]);
    if let Some(caller) = thinking.get("block_binding").and_then(Value::as_object) {
        binding.extend(caller.clone());
    }
    if let Some(object) = thinking.as_object_mut() {
        object.insert("block_binding".to_owned(), Value::Object(binding));
    }
    Some(thinking)
}

fn output_config(effort: Option<String>, format: Option<Value>) -> Option<Value> {
    if effort.is_none() && format.is_none() {
        return None;
    }
    let mut config = JsonObject::new();
    if let Some(effort) = effort {
        config.insert("effort".to_owned(), json!(effort));
    }
    if let Some(format) = format {
        config.insert("format".to_owned(), format);
    }
    Some(Value::Object(config))
}
