//! Hosted tools: provider-run tools whose completed items become a provider-executed call and result.

use serde_json::{Map, Value, json};

use super::Flavor;
use super::usage::whole_numbers;
use crate::error::AiError;
use crate::event::Event;
use crate::types::{Native, ToolContent, ToolResult};

/// How a hosted item becomes a call: its tool name, its input and, when it has one, its result.
pub struct Hosted {
    pub name: &'static str,
    pub input: fn(&Value) -> Value,
    pub result: Option<ResultFn>,
}

/// Turns a hosted item's output into the tool result it replays as.
pub type ResultFn = fn(&Value) -> Result<ToolResult, AiError>;

/// The hosted item types the baseline protocol turns into calls.
const COMMON: [(&str, Hosted); 4] = [
    ("web_search_call", Hosted { name: "web_search", input: action, result: None }),
    ("file_search_call", Hosted { name: "file_search", input: file_search_input, result: None }),
    ("code_interpreter_call", Hosted { name: "code_interpreter", input: code_input, result: None }),
    ("mcp_call", Hosted { name: "mcp", input: mcp_input, result: None }),
];

/// The OpenAI-only hosted item types, in addition to the common ones.
const OPENAI: [(&str, Hosted); 11] = [
    ("web_search_preview_call", Hosted { name: "web_search_preview", input: action, result: None }),
    ("computer_call", Hosted { name: "computer_use", input: action, result: None }),
    (
        "image_generation_call",
        Hosted { name: "image_generation", input: empty_object, result: Some(image_result) },
    ),
    (
        "video_metadata_call",
        Hosted { name: "video_read", input: without_id_and_type, result: None },
    ),
    (
        "video_metadata_call_output",
        Hosted { name: "video_read", input: call_id_only, result: None },
    ),
    ("video_read_call", Hosted { name: "video_read", input: without_id_and_type, result: None }),
    ("video_read_call_output", Hosted { name: "video_read", input: call_id_only, result: None }),
    (
        "reasoning_deadline",
        Hosted { name: "reasoning_deadline", input: deadline_input, result: None },
    ),
    (
        "current_time_reminder",
        Hosted { name: "current_time_reminder", input: current_time_input, result: None },
    ),
    ("clock_call", Hosted { name: "clock", input: call_id_only, result: None }),
    ("clock_call_output", Hosted { name: "clock", input: call_id_only, result: None }),
];

/// The hosted definition an item type has for this flavor, if it has one.
pub fn definition(flavor: Flavor, kind: &str) -> Option<&'static Hosted> {
    let common = COMMON.iter().find(|(name, _)| *name == kind).map(|(_, h)| h);
    let extra = (flavor == Flavor::OpenAi)
        .then(|| OPENAI.iter().find(|(name, _)| *name == kind).map(|(_, h)| h))
        .flatten();
    common.or(extra)
}

fn action(item: &Value) -> Value {
    item.get("action").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}))
}

fn empty_object(_: &Value) -> Value {
    json!({})
}

fn file_search_input(item: &Value) -> Value {
    json!({ "queries": item.get("queries").cloned().unwrap_or_else(|| json!([])) })
}

fn code_input(item: &Value) -> Value {
    pick(item, &["code", "container_id"])
}

fn mcp_input(item: &Value) -> Value {
    pick(item, &["server_label", "name", "arguments"])
}

/// The named fields the item has; a missing field is left out, as the TypeScript object does.
fn pick(item: &Value, keys: &[&str]) -> Value {
    let fields: Map<String, Value> = keys
        .iter()
        .filter_map(|key| item.get(*key).map(|value| ((*key).to_owned(), value.clone())))
        .collect();
    Value::Object(fields)
}

/// The call's request for a video read: every field but its id and type.
fn without_id_and_type(item: &Value) -> Value {
    let mut fields = item.as_object().cloned().unwrap_or_default();
    fields.remove("id");
    fields.remove("type");
    Value::Object(fields)
}

fn call_id_only(item: &Value) -> Value {
    pick(item, &["call_id"])
}

fn deadline_input(item: &Value) -> Value {
    let mut fields = match pick(item, &["deadline"]) {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    if let Some(reason) = item.get("reason").filter(|r| !r.is_null()) {
        fields.insert("reason".to_owned(), reason.clone());
    }
    Value::Object(fields)
}

fn current_time_input(item: &Value) -> Value {
    pick(item, &["current_time"])
}

/// An image generation result: the decoded image as a file, or the error, or the item itself.
fn image_result(item: &Value) -> Result<ToolResult, AiError> {
    let result = item.get("result").and_then(Value::as_str).filter(|r| !r.is_empty());
    if let Some(encoded) = result {
        if !is_base64(encoded) {
            return Err(AiError::invalid_output(
                "OpenAI Responses returned invalid image base64",
                None,
            ));
        }
        let format = item.get("output_format").and_then(Value::as_str).unwrap_or("png");
        return Ok(ToolResult::Content(vec![ToolContent::File {
            uri: format!("data:image/{format};base64,{encoded}"),
            mime: format!("image/{format}"),
            name: None,
        }]));
    }
    match item.get("error").filter(|e| !e.is_null()) {
        Some(error) => Ok(ToolResult::Error(error.clone())),
        None => Ok(ToolResult::Json(item.clone())),
    }
}

/// Strict base64: four-character groups over the standard alphabet, with padding only at the end.
fn is_base64(text: &str) -> bool {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return false;
    }
    let padding = bytes.iter().rev().take_while(|b| **b == b'=').count();
    if padding > 2 {
        return false;
    }
    bytes[..bytes.len() - padding]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
}

/// The completed hosted item as a provider-executed call followed by its result.
pub fn on_done(item: &Value, hosted: &Hosted, native: &Native) -> Result<Vec<Event>, AiError> {
    let mut item = item.clone();
    whole_numbers(&mut item);
    let item = &item;
    let id = item.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let result = match hosted.result {
        Some(build) => build(item)?,
        None => match item.get("error").filter(|e| !e.is_null()) {
            Some(error) => ToolResult::Error(error.clone()),
            None => ToolResult::Json(item.clone()),
        },
    };
    Ok(vec![
        Event::ToolCall {
            id: id.clone(),
            name: hosted.name.to_owned(),
            namespace: None,
            input: (hosted.input)(item),
            provider_executed: Some(true),
            native: Some(native.clone()),
        },
        Event::ToolResult {
            id,
            name: hosted.name.to_owned(),
            namespace: None,
            result,
            provider_executed: Some(true),
            native: Some(native.clone()),
        },
    ])
}

/// Whether a replayed item is a hosted item the flavor keeps whole, so a follow-up can send it back.
pub fn is_replayable(value: &Value, flavor: Flavor) -> bool {
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return false;
    };
    if definition(flavor, kind).is_none() {
        return false;
    }
    let has = |key: &str| value.get(key).and_then(Value::as_str).is_some();
    match kind {
        "reasoning_deadline" => has("id") && has("deadline"),
        "current_time_reminder" => has("id") && has("current_time"),
        "clock_call" | "clock_call_output" => has("id") && has("call_id"),
        "video_metadata_call"
        | "video_metadata_call_output"
        | "video_read_call"
        | "video_read_call_output" => has("id") && has("call_id"),
        _ => has("id"),
    }
}
