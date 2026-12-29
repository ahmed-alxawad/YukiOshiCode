//! Lowers the conversation into Anthropic messages. System updates are held and placed where
//! the API accepts them: after a user turn, or as wrapped user text when it does not.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::error::AiError;
use crate::prepare;
use crate::shared;
use crate::types::{
    CacheHint, Message, Native, Part, Request, Role, ToolChanges, ToolContent, ToolEntry,
    ToolResult, ToolResultPart,
};

use super::ROUTE;
use super::blocks::{self, obj, put_cache};
use super::errors::unsupported_assistant;
use super::media::{self, Asset};
use super::model::{self, Keys};

const DEFAULT_EFFORT: &str = "high";

/// The effort a request ends with, and the messages that go to the body. Effort markers
/// are dropped when the last one disagrees with the request's effort.
pub struct Plan<'a> {
    pub effort: Option<String>,
    pub messages: Vec<&'a Message>,
}

pub fn plan(request: &Request, current: Option<String>) -> Plan<'_> {
    let markers: Vec<&Part> = request.messages.iter().filter_map(effort_marker).collect();
    let (effort, keep) = match (markers.first(), markers.last()) {
        (Some(first), Some(last)) => {
            if effort_of(last) == current.as_deref() {
                (previous_of(first).map(str::to_owned), true)
            } else {
                (current, false)
            }
        }
        _ => (current, true),
    };
    let messages = request
        .messages
        .iter()
        .filter(|message| keep || effort_marker(message).is_none())
        .collect();
    Plan { effort, messages }
}

/// A system message that only sets the effort from this point on.
pub fn effort_marker(message: &Message) -> Option<&Part> {
    match message.content.as_slice() {
        [part @ Part::Effort { .. }] if message.role == Role::System => Some(part),
        _ => None,
    }
}

fn effort_of(part: &Part) -> Option<&str> {
    match part {
        Part::Effort { effort, .. } => effort.as_deref(),
        _ => None,
    }
}

fn previous_of(part: &Part) -> Option<&str> {
    match part {
        Part::Effort { previous, .. } => previous.as_deref(),
        _ => None,
    }
}

/// Whether a tool change at `index` can be sent in place: a user or tool turn must come
/// before it and the model must take native system messages.
pub fn tool_update_placeable(request: &Request, index: usize) -> bool {
    if !model::supports_native_system_updates(request) {
        return false;
    }
    let end = request
        .messages
        .iter()
        .enumerate()
        .position(|(at, next)| at > index && next.role == Role::Assistant)
        .unwrap_or(request.messages.len());
    request.messages[..end]
        .iter()
        .rev()
        .find(|message| message.role != Role::System)
        .is_some_and(|message| matches!(message.role, Role::User | Role::Tool))
}

/// Lowers the planned messages into the body's `messages` array.
pub fn lower<'a>(request: &'a Request, messages: &[&'a Message]) -> Result<Vec<Value>, AiError> {
    let mut lowering = Lowering {
        request,
        keys: model::keys(request),
        native_updates: model::supports_native_system_updates(request),
        out: Vec::new(),
        held: Vec::new(),
    };
    for (index, &message) in messages.iter().enumerate() {
        lowering.message(messages, index, message)?;
    }
    lowering.release_held()?;
    Ok(lowering.out)
}

struct Lowering<'a> {
    request: &'a Request,
    keys: Keys<'a>,
    native_updates: bool,
    out: Vec<Value>,
    held: Vec<&'a Message>,
}

impl<'a> Lowering<'a> {
    fn message(
        &mut self,
        all: &[&'a Message],
        index: usize,
        message: &'a Message,
    ) -> Result<(), AiError> {
        match message.role {
            Role::System => self.system(all, index, message),
            Role::User => self.user(message),
            Role::Assistant => self.assistant(message),
            Role::Tool => self.tool_results(message),
        }
    }

    fn system(
        &mut self,
        all: &[&'a Message],
        index: usize,
        message: &'a Message,
    ) -> Result<(), AiError> {
        if let Some(marker) = effort_marker(message) {
            self.out.push(effort_message(marker));
            return Ok(());
        }
        if message.tools.is_some() {
            self.held.push(message);
            return Ok(());
        }
        if splits_local_tool_results(all, index) {
            return Err(AiError::invalid_request(
                "Anthropic Messages system updates cannot split a local tool call from its tool result",
            ));
        }
        if self.native_updates {
            self.held.push(message);
            return Ok(());
        }
        let block = wrapped_update(message)?;
        append_to_user_turn(&mut self.out, block);
        Ok(())
    }

    /// Puts held updates where they fit: native system messages after a user or tool turn,
    /// otherwise wrapped user text.
    fn release_held(&mut self) -> Result<(), AiError> {
        let native = accepts_native_system(self.out.iter().rev().find(|m| role_of(m) != "system"));
        for message in std::mem::take(&mut self.held) {
            match &message.tools {
                Some(changes) => self.release_tools(message, changes, native)?,
                None if native => self.out.push(system_message(native_blocks(message)?)),
                None => {
                    let block = wrapped_update(message)?;
                    append_to_user_turn(&mut self.out, block);
                }
            }
        }
        Ok(())
    }

    fn release_tools(
        &mut self,
        message: &Message,
        changes: &ToolChanges,
        native: bool,
    ) -> Result<(), AiError> {
        if !native {
            return Err(AiError::invalid_request(
                "Anthropic Messages tool updates must follow a user message or tool result",
            ));
        }
        let content = tool_update_content(message, changes)?;
        if !content.is_empty() {
            self.out.push(system_message(content));
        }
        Ok(())
    }

    fn user(&mut self, message: &Message) -> Result<(), AiError> {
        let mut content = Vec::new();
        for part in &message.content {
            match part {
                Part::Text { text, cache, .. } if !text.trim().is_empty() => {
                    content.push(blocks::text_block(text, cache.as_ref()));
                }
                Part::Media(media) => {
                    let marker = blocks::cache_control(media.cache.as_ref());
                    content.push(media::lower(&Asset::from_part(media), self.keys, marker)?);
                }
                _ => {}
            }
        }
        if !content.is_empty() {
            self.out.push(json!({ "role": "user", "content": content }));
        }
        Ok(())
    }

    fn assistant(&mut self, message: &Message) -> Result<(), AiError> {
        let mut content = Vec::new();
        for part in &message.content {
            if let Some(block) = self.assistant_block(part)? {
                content.push(block);
            }
        }
        if content.is_empty() {
            return Ok(());
        }
        self.release_held()?;
        self.out.push(json!({ "role": "assistant", "content": content }));
        Ok(())
    }

    fn assistant_block(&self, part: &Part) -> Result<Option<Value>, AiError> {
        match part {
            Part::Compaction { provider, text, .. } => {
                if provider != self.keys.provider {
                    return Err(AiError::invalid_request(
                        "Compaction state must be replayed to its originating provider and API",
                    ));
                }
                Ok(Some(json!({ "type": "compaction", "content": text })))
            }
            Part::Text { text, cache, .. } => {
                Ok((!text.trim().is_empty()).then(|| blocks::text_block(text, cache.as_ref())))
            }
            Part::Reasoning { text, encrypted, native, .. } => {
                Ok(self.reasoning_block(text, encrypted.as_deref(), native.as_ref()))
            }
            Part::ToolCall(call) if call.provider_executed == Some(true) => {
                Ok(Some(server_tool_call(call)))
            }
            Part::ToolCall(call) => Ok(Some(tool_call(call))),
            Part::ToolResult(result) if result.provider_executed == Some(true) => {
                self.server_tool_result(result).map(Some)
            }
            _ => Err(unsupported_assistant()),
        }
    }

    /// Visible thinking goes back with its signature. Thinking that was redacted goes back as
    /// the opaque payload. Thinking without a signature is kept only where the host accepts it.
    fn reasoning_block(
        &self,
        text: &str,
        encrypted: Option<&str>,
        native: Option<&Native>,
    ) -> Option<Value> {
        let key = self.keys.metadata;
        let signature = encrypted.or_else(|| native_str(native, key, "signature"));
        if let (None, Some(data)) = (signature, native_str(native, key, "redactedData")) {
            return Some(json!({ "type": "redacted_thinking", "data": data }));
        }
        match signature {
            Some(signature) if !signature.trim().is_empty() => {
                Some(json!({ "type": "thinking", "thinking": text, "signature": signature }))
            }
            _ => {
                let keep = !text.trim().is_empty()
                    && !model::require_thinking_signature(self.request, signature);
                keep.then(|| json!({ "type": "thinking", "thinking": text, "signature": "" }))
            }
        }
    }

    fn server_tool_result(&self, result: &ToolResultPart) -> Result<Value, AiError> {
        let wire = server_result_type(&result.name).ok_or_else(|| {
            AiError::invalid_request(format!(
                "Anthropic Messages does not know how to round-trip server tool result for {}",
                result.name
            ))
        })?;
        let replay = native_value(result.native.as_ref(), self.keys.metadata, "result");
        let payload = replay.unwrap_or_else(|| result_value(&result.result));
        Ok(json!({ "type": wire, "tool_use_id": blocks::scrub_id(&result.id), "content": payload }))
    }

    fn tool_results(&mut self, message: &Message) -> Result<(), AiError> {
        let content = message
            .content
            .iter()
            .filter_map(|part| match part {
                Part::ToolResult(result) => Some(result),
                _ => None,
            })
            .map(|result| self.tool_result_block(result))
            .collect::<Result<Vec<_>, _>>()?;
        match self.out.last_mut() {
            Some(last) if is_tool_result_turn(last) => {
                if let Some(Value::Array(blocks)) = last.get_mut("content") {
                    blocks.extend(content);
                }
            }
            _ => self.out.push(json!({ "role": "user", "content": content })),
        }
        Ok(())
    }

    fn tool_result_block(&self, result: &ToolResultPart) -> Result<Value, AiError> {
        let mut block = obj([
            ("type", json!("tool_result")),
            ("tool_use_id", json!(blocks::scrub_id(&result.id))),
            ("content", self.tool_result_content(result)?),
        ]);
        if matches!(result.result, ToolResult::Error(_)) {
            block.insert("is_error".to_owned(), json!(true));
        }
        put_cache(&mut block, result.cache.as_ref());
        Ok(Value::Object(block))
    }

    /// Text, JSON and error results are one string. Content results keep their media blocks.
    fn tool_result_content(&self, result: &ToolResultPart) -> Result<Value, AiError> {
        match &result.result {
            ToolResult::Content(items) => items
                .iter()
                .map(|item| self.content_item(item))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            _ => Ok(Value::String(shared::tool_result_text(result))),
        }
    }

    fn content_item(&self, item: &ToolContent) -> Result<Value, AiError> {
        match item {
            ToolContent::Text { text } => Ok(json!({ "type": "text", "text": text })),
            ToolContent::File { uri, mime, name } => {
                let asset = Asset::from_tool_file(uri, mime, name.as_deref());
                media::lower(&asset, self.keys, None)
            }
        }
    }
}

fn role_of(message: &Value) -> &str {
    message.get("role").and_then(Value::as_str).unwrap_or_default()
}

fn content_types(message: &Value) -> impl Iterator<Item = &str> {
    message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("type").and_then(Value::as_str))
}

/// A native system message follows a user turn, or a paused server-tool turn.
fn accepts_native_system(last: Option<&Value>) -> bool {
    match last {
        Some(message) if role_of(message) == "user" => true,
        Some(message) if role_of(message) == "assistant" => {
            message
                .get("content")
                .and_then(Value::as_array)
                .and_then(|blocks| blocks.last())
                .and_then(|block| block.get("type"))
                .and_then(Value::as_str)
                == Some("server_tool_use")
        }
        _ => false,
    }
}

fn is_tool_result_turn(message: &Value) -> bool {
    role_of(message) == "user" && content_types(message).all(|kind| kind == "tool_result")
}

fn append_to_user_turn(out: &mut Vec<Value>, block: Value) {
    if let Some(content) = out
        .last_mut()
        .filter(|message| role_of(message) == "user")
        .and_then(|message| message.get_mut("content"))
        .and_then(Value::as_array_mut)
    {
        content.push(block);
    } else {
        out.push(json!({ "role": "user", "content": [block] }));
    }
}

fn system_message(content: Vec<Value>) -> Value {
    json!({ "role": "system", "content": content })
}

fn effort_message(marker: &Part) -> Value {
    let effort = effort_of(marker).unwrap_or(DEFAULT_EFFORT);
    json!({ "role": "system", "content": [], "output_config": { "effort": effort } })
}

/// Whether a local tool call before `index` still waits for its result. A system text update
/// cannot go between the two.
fn splits_local_tool_results(messages: &[&Message], index: usize) -> bool {
    let mut pending: HashSet<&str> = HashSet::new();
    for message in &messages[..index] {
        for part in &message.content {
            match (message.role, part) {
                (Role::Assistant, Part::ToolCall(call)) if call.provider_executed != Some(true) => {
                    pending.insert(call.id.as_str());
                }
                (Role::Tool, Part::ToolResult(result)) => {
                    pending.remove(result.id.as_str());
                }
                _ => {}
            }
        }
    }
    !pending.is_empty()
}

/// The text of a system update, as text blocks with their cache markers.
fn system_texts(message: &Message) -> Result<Vec<(&str, Option<&CacheHint>)>, AiError> {
    message
        .content
        .iter()
        .map(|part| match part {
            Part::Text { text, cache, .. } => Ok((text.as_str(), cache.as_ref())),
            _ => Err(shared::unsupported_content(ROUTE, "system", &["text"])),
        })
        .collect()
}

fn native_blocks(message: &Message) -> Result<Vec<Value>, AiError> {
    Ok(system_texts(message)?
        .into_iter()
        .map(|(text, cache)| blocks::text_block(text, cache))
        .collect())
}

/// A system update sent as user text, wrapped so the model sees it in order.
fn wrapped_update(message: &Message) -> Result<Value, AiError> {
    let parts = system_texts(message)?;
    let joined = shared::join_text(parts.iter().map(|(text, _)| *text));
    let cache = parts.last().and_then(|(_, cache)| *cache);
    let mut block =
        obj([("type", json!("text")), ("text", json!(shared::wrap_system_update(&joined)))]);
    put_cache(&mut block, cache);
    Ok(Value::Object(block))
}

/// Added and removed tools first, then the update's own text.
fn tool_update_content(message: &Message, changes: &ToolChanges) -> Result<Vec<Value>, AiError> {
    let mut content: Vec<Value> = prepare::flatten_tools(&changes.add)
        .iter()
        .filter_map(ToolEntry::definition)
        .map(|definition| {
            json!({
                "type": "tool_addition",
                "tool": { "type": "tool_definition", "definition": blocks::tool(definition) }
            })
        })
        .collect();
    content.extend(changes.remove.iter().map(|name| {
        json!({ "type": "tool_removal", "tool": { "type": "tool_reference", "name": name } })
    }));
    if !message.content.is_empty() {
        content.extend(native_blocks(message)?);
    }
    Ok(content)
}

fn tool_call(call: &crate::types::ToolCallPart) -> Value {
    let mut block = obj([
        ("type", json!("tool_use")),
        ("id", json!(blocks::scrub_id(&call.id))),
        ("name", json!(call.name)),
        ("input", call.input.clone()),
    ]);
    put_cache(&mut block, call.cache.as_ref());
    Value::Object(block)
}

fn server_tool_call(call: &crate::types::ToolCallPart) -> Value {
    json!({
        "type": "server_tool_use",
        "id": blocks::scrub_id(&call.id),
        "name": call.name,
        "input": call.input,
    })
}

/// The block type a provider-run tool's result is sent back as.
fn server_result_type(name: &str) -> Option<&'static str> {
    match name {
        "web_search" => Some("web_search_tool_result"),
        "code_execution" => Some("code_execution_tool_result"),
        "web_fetch" => Some("web_fetch_tool_result"),
        _ => None,
    }
}

fn result_value(result: &ToolResult) -> Value {
    match result {
        ToolResult::Json(value) | ToolResult::Text(value) | ToolResult::Error(value) => {
            value.clone()
        }
        ToolResult::Content(items) => serde_json::to_value(items).unwrap_or(Value::Null),
    }
}

/// A string field of a provider's `native` data, when the part carries one.
fn native_str<'n>(native: Option<&'n Native>, provider: &str, field: &str) -> Option<&'n str> {
    native?.get(provider)?.get(field)?.as_str()
}

/// A field of a provider's `native` data, unless it is absent or null.
fn native_value(native: Option<&Native>, provider: &str, field: &str) -> Option<Value> {
    native?.get(provider)?.get(field).filter(|value| !value.is_null()).cloned()
}
