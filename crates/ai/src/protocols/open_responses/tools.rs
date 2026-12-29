//! Tool definitions, forced tool choice and parallel calls in the Responses shape.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::options::{AllowedTools, Options};
use crate::error::AiError;
use crate::prepare::flatten_tools;
use crate::protocols::freeform::{self, Custom};
use crate::types::{Request, ToolChoice, ToolDefinition, ToolEntry};

/// A plain function tool, which takes no provider-native definition.
pub fn lower_function(route: &str, tool: &ToolDefinition) -> Result<Value, AiError> {
    if tool.native.is_some() {
        return Err(AiError::invalid_request(format!(
            "{route} does not support provider-native tool {}",
            tool.name
        )));
    }
    let mut value = json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.input_schema,
        // The common tool definition does not express Responses strict-schema policy.
        "strict": false,
    });
    mark_async(&mut value, tool);
    Ok(value)
}

/// A freeform tool as a custom tool, with its grammar when the model takes one.
pub fn lower_custom(tool: &ToolDefinition, custom: &Custom) -> Value {
    let format = match freeform::grammar(custom) {
        Some((syntax, definition)) => {
            json!({ "type": "grammar", "syntax": syntax, "definition": definition })
        }
        None => json!({ "type": "text" }),
    };
    let mut value = json!({
        "type": "custom",
        "name": tool.name,
        "description": freeform::description(tool, custom),
        "format": format,
    });
    mark_async(&mut value, tool);
    value
}

fn mark_async(value: &mut Value, tool: &ToolDefinition) {
    if tool.is_async == Some(true) {
        value["async"] = json!(true);
    }
}

/// Every tool of a flat list, freeform ones as custom tools.
pub fn lower_flat(
    route: &str,
    tools: &[&ToolDefinition],
    custom: &HashMap<String, Custom>,
) -> Result<Vec<Value>, AiError> {
    tools
        .iter()
        .map(|tool| match custom.get(&tool.name) {
            Some(definition) => Ok(lower_custom(tool, definition)),
            None => lower_function(route, tool),
        })
        .collect()
}

/// A named tool in a forced choice: a custom tool when it is freeform.
pub fn named_tool(name: &str, custom: &HashMap<String, Custom>) -> Value {
    let kind = if custom.contains_key(name) { "custom" } else { "function" };
    json!({ "type": kind, "name": name })
}

/// The choice as the plain Responses shape.
pub fn lower_choice(choice: &ToolChoice, custom: &HashMap<String, Custom>) -> Value {
    match choice {
        ToolChoice::Auto { .. } => json!("auto"),
        ToolChoice::None { .. } => json!("none"),
        ToolChoice::Required { .. } => json!("required"),
        ToolChoice::Tool { name, .. } => named_tool(name, custom),
    }
}

/// The allowed-tools choice, when the request limits the model to some named tools.
pub fn allowed_tools(allowed: &AllowedTools, custom: &HashMap<String, Custom>) -> Value {
    let tools: Vec<Value> =
        allowed.tool_names.iter().map(|name| named_tool(name, custom)).collect();
    json!({ "type": "allowed_tools", "mode": allowed.mode, "tools": tools })
}

/// The tool choice a body sends: none without tools, else the allowed list or the request's choice.
pub fn choice_for(
    request: &Request,
    options: &Options,
    custom: &HashMap<String, Custom>,
    lower: impl Fn(&ToolChoice) -> Value,
) -> Option<Value> {
    let no_tools = flatten_tools(&request.tools).is_empty() && !adds_tools(request);
    if no_tools {
        return None;
    }
    if let Some(allowed) = &options.allowed_tools {
        return Some(allowed_tools(allowed, custom));
    }
    request.tool_choice.as_ref().map(lower)
}

/// Whether a tool change in the conversation adds a tool.
pub fn adds_tools(request: &Request) -> bool {
    request.messages.iter().any(|m| m.tools.as_ref().is_some_and(|c| !c.add.is_empty()))
}

/// The request's parallel-call flag: the configured one, else the inverse of the choice's disable flag.
pub fn parallel_tool_calls(request: &Request, options: &Options) -> Option<bool> {
    options.parallel_tool_calls.or_else(|| {
        request
            .tool_choice
            .as_ref()
            .and_then(ToolChoice::disable_parallel_tool_use)
            .map(|disabled| !disabled)
    })
}

/// The top-level definitions of a request, flat, for the baseline protocol.
pub fn definitions(request: &Request) -> Vec<&ToolDefinition> {
    request.tools.iter().filter_map(ToolEntry::definition).collect()
}
