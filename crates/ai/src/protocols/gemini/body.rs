//! The Gemini request body: generation settings, system text, tools and the lowered conversation.

use serde_json::{Number, Value, json};

use super::contents;
use super::options::{Options, Thinking};
use crate::error::AiError;
use crate::types::{JsonObject, Request, ToolChoice, ToolDefinition, ToolEntry};

/// Gemini 2.5 rejects a budget under the model's minimum: 512 on Flash-Lite, the highest.
const MIN_THINKING_BUDGET: i64 = 512;

pub fn build(request: &Request) -> Result<JsonObject, AiError> {
    let options = Options::from_native(request.native.as_ref());
    let mut body = JsonObject::new();
    if let Some(cached) = options.cached_content {
        body.insert("cachedContent".to_owned(), json!(cached));
    }
    body.insert("contents".to_owned(), Value::Array(contents::lower(request)?));
    if let Some(settings) = options.safety_settings {
        body.insert("safetySettings".to_owned(), Value::Array(settings));
    }
    if let Some(tier) = options.service_tier {
        body.insert("serviceTier".to_owned(), json!(tier));
    }
    if let Some(system) = system_instruction(request) {
        body.insert("systemInstruction".to_owned(), system);
    }
    let declarations = declarations(request);
    if !declarations.is_empty() {
        body.insert("tools".to_owned(), json!([{ "functionDeclarations": declarations }]));
        if let Some(choice) = &request.tool_choice {
            body.insert("toolConfig".to_owned(), tool_config(choice));
        }
    }
    let generation = generation_config(request, options.thinking);
    if !generation.is_empty() {
        body.insert("generationConfig".to_owned(), Value::Object(generation));
    }
    Ok(body)
}

fn system_instruction(request: &Request) -> Option<Value> {
    if request.system.is_empty() {
        return None;
    }
    let parts: Vec<Value> =
        request.system.iter().map(|part| json!({ "text": part.text })).collect();
    Some(json!({ "parts": parts }))
}

/// Tool schemas go in `parametersJsonSchema`, which takes standard JSON Schema.
fn declarations(request: &Request) -> Vec<Value> {
    request.tools.iter().filter_map(ToolEntry::definition).map(declaration).collect()
}

fn declaration(tool: &ToolDefinition) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "parametersJsonSchema": tool.input_schema,
    })
}

fn tool_config(choice: &ToolChoice) -> Value {
    let calling = match choice {
        ToolChoice::Auto { .. } => json!({ "mode": "AUTO" }),
        ToolChoice::None { .. } => json!({ "mode": "NONE" }),
        ToolChoice::Required { .. } => json!({ "mode": "ANY" }),
        ToolChoice::Tool { name, .. } => json!({ "mode": "ANY", "allowedFunctionNames": [name] }),
    };
    json!({ "functionCallingConfig": calling })
}

fn generation_config(request: &Request, thinking: Option<Thinking>) -> JsonObject {
    let settings = &request.generation;
    let mut config = JsonObject::new();
    put_number(&mut config, "maxOutputTokens", settings.max_tokens.as_ref());
    put_number(&mut config, "temperature", settings.temperature.as_ref());
    put_number(&mut config, "topP", settings.top_p.as_ref());
    put_number(&mut config, "topK", settings.top_k.as_ref());
    put_number(&mut config, "frequencyPenalty", settings.frequency_penalty.as_ref());
    put_number(&mut config, "presencePenalty", settings.presence_penalty.as_ref());
    put_number(&mut config, "seed", settings.seed.as_ref());
    if let Some(stop) = &settings.stop {
        config.insert("stopSequences".to_owned(), json!(stop));
    }
    if let Some(thinking) = thinking {
        let thinking = thinking_config(thinking, settings.max_tokens.as_ref());
        config.insert("thinkingConfig".to_owned(), thinking);
    }
    config
}

fn put_number(config: &mut JsonObject, key: &str, value: Option<&Number>) {
    if let Some(value) = value {
        config.insert(key.to_owned(), Value::Number(value.clone()));
    }
}

/// Thoughts are included unless the caller turns them off. The budget keeps room for the answer.
fn thinking_config(thinking: Thinking, max_tokens: Option<&Number>) -> Value {
    let mut config = JsonObject::new();
    if let Some(level) = thinking.level {
        config.insert("thinkingLevel".to_owned(), json!(level));
    }
    config.insert("includeThoughts".to_owned(), json!(thinking.include_thoughts.unwrap_or(true)));
    if let Some(budget) = thinking.budget {
        config.insert("thinkingBudget".to_owned(), Value::Number(fit_budget(&budget, max_tokens)));
    }
    Value::Object(config)
}

/// Caps a thinking budget at half the output limit, because thinking counts against that limit
/// and a budget near it would leave the answer empty.
fn fit_budget(budget: &Number, max_tokens: Option<&Number>) -> Number {
    let (Some(value), Some(max)) = (budget.as_f64(), max_tokens.and_then(Number::as_f64)) else {
        return budget.clone();
    };
    if value <= max / 2.0 {
        return budget.clone();
    }
    let cap = (max / 2.0).floor().max(MIN_THINKING_BUDGET as f64);
    Number::from(cap as i64)
}
