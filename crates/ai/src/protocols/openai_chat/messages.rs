//! Lowering of user, assistant and tool messages into Chat messages.

use serde_json::{Map, Value, json};

use super::content::{self, Asset, CacheBudget, text_part};
use super::reasoning::{self, Detail};
use crate::error::AiError;
use crate::shared::{self, tool_result_text};
use crate::types::{Native, Part, ToolCallPart, ToolContent, ToolResult};

/// How tool-call ids are written for this model and provider.
#[derive(Clone, Copy)]
pub enum IdStyle {
    Identity,
    /// Mistral's templates want nine alphanumeric characters.
    Mistral,
    /// Claude through a gateway accepts only `[A-Za-z0-9_-]`.
    Claude,
    /// OpenAI and Azure cap call ids at 40 characters.
    Truncate40,
}

impl IdStyle {
    pub fn apply(self, id: &str) -> String {
        match self {
            Self::Identity => id.to_owned(),
            Self::Mistral => {
                let mut nine: String =
                    id.chars().filter(char::is_ascii_alphanumeric).take(9).collect();
                while nine.chars().count() < 9 {
                    nine.push('0');
                }
                nine
            }
            Self::Claude => id
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                .collect(),
            Self::Truncate40 => id.chars().take(40).collect(),
        }
    }
}

/// What lowering one request needs beyond the messages themselves.
pub struct Lowering<'a> {
    /// Freeform tools of the request, which replay as custom tool calls.
    pub custom: &'a std::collections::HashMap<String, crate::protocols::freeform::Custom>,
    pub route: &'a str,
    pub metadata_key: &'a str,
    pub budget: CacheBudget,
    pub ids: IdStyle,
    pub configured_field: Option<&'a str>,
    pub require_reasoning: bool,
    pub require_assistant_content: bool,
}

impl Lowering<'_> {
    fn provider_field<'v>(&self, native: Option<&'v Native>, field: &str) -> Option<&'v Value> {
        native?.get(self.metadata_key)?.get(field)
    }
}

pub fn lower_user(lowering: &mut Lowering<'_>, parts: &[Part]) -> Result<Value, AiError> {
    let mut content_parts = Vec::new();
    for part in parts {
        match part {
            Part::Text { text, cache, .. } => {
                let control = lowering.budget.control(cache.as_ref());
                content_parts.push(text_part(text, control));
            }
            Part::Media(media) => {
                let asset = Asset::from_media(&media.media)
                    .ok_or_else(|| content::inline_required(lowering.route, "ref"))?;
                let media_type = media.media.media_type().unwrap_or("application/octet-stream");
                content_parts.push(content::media_part(
                    lowering.route,
                    &asset,
                    media_type,
                    media.filename.as_deref(),
                )?);
            }
            _ => {}
        }
    }
    let all_plain = content_parts
        .iter()
        .all(|p| p.get("type") == Some(&json!("text")) && p.get("cache_control").is_none());
    if all_plain {
        let joined: String =
            content_parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect();
        return Ok(json!({ "role": "user", "content": joined }));
    }
    Ok(json!({ "role": "user", "content": content_parts }))
}

/// One reasoning part as the assistant message needs it.
struct Reasoning<'a> {
    text: &'a str,
    native: Option<&'a Native>,
}

pub fn lower_assistant(lowering: &mut Lowering<'_>, parts: &[Part]) -> Result<Value, AiError> {
    let mut texts: Vec<Value> = Vec::new();
    let mut plain_text = String::new();
    let mut reasoning_parts: Vec<Reasoning<'_>> = Vec::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    for part in parts {
        match part {
            Part::Text { text, cache, .. } => {
                let control = lowering.budget.control(cache.as_ref());
                plain_text.push_str(text);
                texts.push(text_part(text, control));
            }
            Part::Reasoning { text, native, .. } => {
                reasoning_parts.push(Reasoning { text, native: native.as_ref() })
            }
            Part::ToolCall(call) => tool_calls.push(lower_tool_call(lowering, call)),
            _ => {
                return Err(shared::unsupported_content(
                    lowering.route,
                    "assistant",
                    &["text", "reasoning", "tool-call"],
                ));
            }
        }
    }
    let mut message = Map::new();
    message.insert("role".to_owned(), json!("assistant"));
    message.insert(
        "content".to_owned(),
        assistant_content(lowering, &texts, &plain_text, !tool_calls.is_empty()),
    );
    if !tool_calls.is_empty() {
        message.insert("tool_calls".to_owned(), Value::Array(tool_calls));
    }
    let details = reasoning_details(lowering, &reasoning_parts);
    let replays_structured = lowering.configured_field.is_none()
        || lowering.configured_field == Some("reasoning_details");
    if let Some(details) = details.as_ref().filter(|_| replays_structured) {
        message.insert(
            "reasoning_details".to_owned(),
            Value::Array(details.iter().map(reasoning::replay).collect()),
        );
    }
    let opaque = last_opaque(lowering, &reasoning_parts);
    if let Some(opaque) = opaque.as_ref().filter(|_| replays_structured) {
        message.insert("reasoning_opaque".to_owned(), json!(opaque));
    }
    let field = reasoning_field(lowering, &reasoning_parts, details.as_deref());
    let text = reasoning_text(lowering, &reasoning_parts, opaque.is_some());
    if let (Some(field), Some(text)) =
        (field.as_deref().filter(|f| *f != "reasoning_details"), text)
    {
        message.insert(field.to_owned(), json!(text));
    }
    Ok(Value::Object(message))
}

fn assistant_content(
    lowering: &Lowering<'_>,
    texts: &[Value],
    plain: &str,
    has_calls: bool,
) -> Value {
    if texts.iter().any(|p| p.get("cache_control").is_some()) {
        return Value::Array(texts.to_vec());
    }
    if texts.is_empty() && has_calls {
        return if lowering.require_assistant_content { json!("") } else { Value::Null };
    }
    json!(plain)
}

fn lower_tool_call(lowering: &Lowering<'_>, call: &ToolCallPart) -> Value {
    let mut value = match lowering.custom.get(&call.name) {
        Some(custom) => {
            let header =
                lowering.provider_field(call.native.as_ref(), "header").and_then(Value::as_str);
            let input = crate::protocols::freeform::to_raw(custom, &call.input, header);
            json!({
                "id": lowering.ids.apply(&call.id),
                "type": "custom",
                "custom": { "name": call.name, "input": input },
            })
        }
        None => json!({
            "id": lowering.ids.apply(&call.id),
            "type": "function",
            "function": { "name": call.name, "arguments": call.input.to_string() },
        }),
    };
    if let Some(extra) = lowering
        .provider_field(call.native.as_ref(), "extraContent")
        .filter(|extra| is_thought_signature(extra))
    {
        value["extra_content"] = extra.clone();
    }
    value
}

/// Gemini's `extra_content` carries `google.thought_signature` as a string; anything else is dropped.
fn is_thought_signature(extra: &Value) -> bool {
    extra.get("google").and_then(|g| g.get("thought_signature")).is_some_and(Value::is_string)
}

/// The reasoning details of an assistant turn, when a part carries them as an array.
fn reasoning_details(lowering: &Lowering<'_>, parts: &[Reasoning<'_>]) -> Option<Vec<Detail>> {
    let arrays: Vec<&Vec<Value>> = parts
        .iter()
        .filter_map(|p| lowering.provider_field(p.native, "reasoningDetails")?.as_array())
        .collect();
    if arrays.is_empty() {
        return None;
    }
    Some(
        arrays
            .into_iter()
            .flatten()
            .filter(|v| reasoning::is_known(v))
            .filter_map(|v| v.as_object().cloned())
            .collect(),
    )
}

fn last_opaque(lowering: &Lowering<'_>, parts: &[Reasoning<'_>]) -> Option<String> {
    parts
        .iter()
        .filter_map(|p| lowering.provider_field(p.native, "reasoningOpaque")?.as_str())
        .next_back()
        .map(str::to_owned)
}

/// Which field carries the reasoning text, following the model's compatibility and what was observed.
fn reasoning_field(
    lowering: &Lowering<'_>,
    parts: &[Reasoning<'_>],
    details: Option<&[Detail]>,
) -> Option<String> {
    let configured = lowering.configured_field;
    if let Some(field) = configured.filter(|_| lowering.require_reasoning || !parts.is_empty()) {
        return Some(field.to_owned());
    }
    if parts.is_empty() {
        return lowering.require_reasoning.then(|| "reasoning_content".to_owned());
    }
    let observed =
        parts.iter().find_map(|p| lowering.provider_field(p.native, "reasoningField")?.as_str());
    if let Some(field) = observed {
        return Some(field.to_owned());
    }
    let fully_structured = parts.iter().all(|p| {
        lowering.provider_field(p.native, "reasoningDetails").is_some_and(Value::is_array)
    });
    if !fully_structured || lowering.require_reasoning {
        return Some("reasoning_content".to_owned());
    }
    if details.is_some_and(|d| d.iter().any(reasoning::is_kimi)) {
        return Some("reasoning_content".to_owned());
    }
    None
}

/// The scalar reasoning text; empty when only an opaque value stands in for it.
fn reasoning_text(
    lowering: &Lowering<'_>,
    parts: &[Reasoning<'_>],
    has_opaque: bool,
) -> Option<String> {
    let text: String = parts.iter().map(|p| p.text).collect();
    if parts.is_empty() || (has_opaque && text.is_empty()) {
        return lowering.require_reasoning.then(String::new);
    }
    Some(text)
}

pub fn lower_tool_results(
    lowering: &mut Lowering<'_>,
    parts: &[&crate::types::ToolResultPart],
) -> Result<(Vec<Value>, Vec<Value>), AiError> {
    let mut messages = Vec::new();
    let mut attachments = Vec::new();
    for part in parts {
        let id = lowering.ids.apply(&part.id);
        let cache = part.cache.as_ref();
        match &part.result {
            ToolResult::Content(items) => {
                let text: Vec<&str> = items
                    .iter()
                    .filter_map(|item| match item {
                        ToolContent::Text { text } => Some(text.as_str()),
                        ToolContent::File { .. } => None,
                    })
                    .collect();
                let control = lowering.budget.control(cache);
                messages.push(tool_message(&id, &text.join("\n"), control));
                for item in items.iter().filter(|i| matches!(i, ToolContent::File { .. })) {
                    push_file(lowering, item, &mut attachments)?;
                }
            }
            _ => {
                let control = lowering.budget.control(cache);
                messages.push(tool_message(&id, &tool_result_text(part), control));
            }
        }
    }
    Ok((messages, attachments))
}

fn push_file(
    lowering: &Lowering<'_>,
    item: &ToolContent,
    attachments: &mut Vec<Value>,
) -> Result<(), AiError> {
    let lowered = content::tool_file_part(lowering.route, item)?;
    let name = match item {
        ToolContent::File { name: Some(name), .. } if !name.is_empty() => Some(name),
        _ => None,
    };
    match name {
        Some(name) if lowered.get("type") != Some(&json!("file")) => {
            attachments.push(json!({ "type": "text", "text": name }));
            attachments.push(lowered);
        }
        _ => attachments.push(lowered),
    }
    Ok(())
}

/// A tool message; the cache marker moves onto a text part, because Chat puts breakpoints on text.
fn tool_message(id: &str, text: &str, control: Option<Value>) -> Value {
    let content = match control {
        Some(control) => json!([text_part(text, Some(control))]),
        None => json!(text),
    };
    json!({ "role": "tool", "tool_call_id": id, "content": content })
}
