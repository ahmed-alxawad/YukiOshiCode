//! Reads one Messages answer. Each server-sent event is checked, then turned into the
//! provider-neutral events: text and reasoning blocks, tool calls, usage and the finish.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{AiError, ErrorKind};
use crate::event::{Event, FinishReason, Usage};
use crate::protocol::Decoder;
use crate::shared;
use crate::stream::{Lifecycle, PendingTool, ToolStream, native};
use crate::types::{Native, Request, ToolResult};

use super::ROUTE;
use super::errors::{
    invalid_event, invalid_stream, provider_message, schema_failure, stream_error,
};
use super::model;
use super::usage::{self, UsageFields};

const SSE_EVENTS: &[&str] = &[
    "message",
    "message_start",
    "message_delta",
    "message_stop",
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
    "ping",
    "error",
];
const BLOCK_TYPES: &[&str] =
    &["text", "thinking", "redacted_thinking", "tool_use", "server_tool_use"];
const RESULT_TYPES: &[(&str, &str)] = &[
    ("web_search_tool_result", "web_search"),
    ("code_execution_tool_result", "code_execution"),
    ("web_fetch_tool_result", "web_fetch"),
];
const DELTA_TYPES: &[&str] =
    &["compaction_delta", "text_delta", "thinking_delta", "signature_delta", "input_json_delta"];

/// The state of one streamed answer.
pub struct Stream {
    provider: String,
    metadata: String,
    compactions: BTreeMap<u64, Option<String>>,
    tools: ToolStream,
    signatures: BTreeMap<u64, Signature>,
    usage: Option<Usage>,
    pending: Option<Pending>,
    lifecycle: Lifecycle,
    finished: bool,
}

/// The signature of a reasoning block. A block that streams its signature in pieces appends.
struct Signature {
    value: String,
    streamed: bool,
}

/// The finish reason the last `message_delta` reported, kept until `message_stop`.
struct Pending {
    reason: FinishReason,
    raw: String,
    detail: Option<String>,
    native: Option<Native>,
}

#[derive(Deserialize)]
struct Frame {
    #[serde(rename = "type")]
    kind: String,
    index: Option<u64>,
    message: Option<MessageStart>,
    content_block: Option<Value>,
    delta: Option<Value>,
    usage: Option<UsageFields>,
    error: Option<ErrorBody>,
}

#[derive(Deserialize)]
struct MessageStart {
    usage: Option<UsageFields>,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: Option<String>,
}

/// The fields of a content block the stream reads. Its `input` and `content` stay raw.
#[derive(Deserialize)]
struct BlockFields {
    id: Option<String>,
    name: Option<String>,
    text: Option<String>,
    thinking: Option<String>,
    signature: Option<String>,
    data: Option<String>,
    tool_use_id: Option<String>,
}

#[derive(Deserialize)]
struct StreamDelta {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    thinking: Option<String>,
    partial_json: Option<String>,
    signature: Option<String>,
    stop_reason: Option<String>,
    stop_sequence: Option<String>,
    stop_details: Option<StopDetails>,
}

#[derive(Deserialize)]
struct StopDetails {
    category: Option<String>,
    explanation: Option<String>,
}

impl Stream {
    pub fn new(request: &Request) -> Self {
        let keys = model::keys(request);
        Self {
            provider: keys.provider.to_owned(),
            metadata: keys.metadata.to_owned(),
            compactions: BTreeMap::new(),
            tools: ToolStream::default(),
            signatures: BTreeMap::new(),
            usage: None,
            pending: None,
            lifecycle: Lifecycle::default(),
            finished: false,
        }
    }

    fn open_text(&mut self, index: Option<u64>, text: Option<&str>, out: &mut Vec<Event>) {
        let Some(text) = text else {
            return;
        };
        let id = text_id(index.unwrap_or(0));
        self.lifecycle.text_start(out, &id, None);
        if !text.is_empty() {
            self.lifecycle.text_delta(out, &id, text, None);
        }
    }

    fn open_thinking(&mut self, frame: &Frame, fields: &BlockFields, out: &mut Vec<Event>) {
        let Some(thinking) = fields.thinking.as_deref() else {
            return;
        };
        let id = reasoning_id(frame.index.unwrap_or(0));
        let metadata = fields
            .signature
            .as_deref()
            .map(|signature| native(&self.metadata, json!({ "signature": signature })));
        self.lifecycle.reasoning_start(out, &id, metadata.clone());
        if !thinking.is_empty() {
            self.lifecycle.reasoning_delta(out, &id, thinking, metadata);
        }
        if let (Some(index), Some(signature)) = (frame.index, &fields.signature) {
            self.signatures.insert(index, Signature { value: signature.clone(), streamed: false });
        }
    }

    /// Redacted thinking arrives whole: an empty reasoning block carrying the payload.
    fn open_redacted(&mut self, frame: &Frame, fields: &BlockFields, out: &mut Vec<Event>) {
        let Some(payload) = fields.data.as_deref() else {
            return;
        };
        let id = reasoning_id(frame.index.unwrap_or(0));
        let metadata = native(&self.metadata, json!({ "redactedData": payload }));
        self.lifecycle.reasoning_start(out, &id, Some(metadata));
    }

    fn open_tool(
        &mut self,
        frame: &Frame,
        block: &Value,
        fields: &BlockFields,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let server = block.get("type").and_then(Value::as_str) == Some("server_tool_use");
        let kind = if server { "server_tool_use" } else { "tool_use" };
        let index =
            frame.index.ok_or_else(|| invalid_stream(format!("Anthropic {kind} missing index")))?;
        let id = fields.id.as_deref().filter(|id| !id.is_empty()).ok_or_else(|| {
            invalid_stream(format!("Anthropic tool_use missing id at index {index}"))
        })?;
        self.lifecycle.start();
        let tool = PendingTool {
            id: id.to_owned(),
            name: fields.name.clone().unwrap_or_default(),
            namespace: None,
            input: initial_input(block.get("input")),
            provider_executed: server,
            native: None,
        };
        out.push(tool.start_event());
        self.tools.start(&tool_key(index), tool);
        Ok(())
    }

    /// A provider-run tool's result arrives whole, with its payload kept for the next request.
    fn open_result(
        &mut self,
        fields: &BlockFields,
        block: &Value,
        kind: &str,
        out: &mut Vec<Event>,
    ) {
        let name =
            RESULT_TYPES.iter().find(|(wire, _)| *wire == kind).map_or(kind, |(_, name)| *name);
        let content = block.get("content").cloned().unwrap_or(Value::Null);
        let error_kind = content
            .as_object()
            .and_then(|fields| fields.get("type"))
            .map(shared::js_string)
            .unwrap_or_default();
        let result = if error_kind.ends_with("_tool_result_error") {
            ToolResult::Error(content.clone())
        } else {
            ToolResult::Json(content.clone())
        };
        let metadata = native(&self.metadata, json!({ "blockType": kind, "result": content }));
        self.lifecycle.start();
        out.push(Event::ToolResult {
            id: fields.tool_use_id.clone().unwrap_or_default(),
            name: name.to_owned(),
            namespace: None,
            result,
            provider_executed: Some(true),
            native: Some(metadata),
        });
    }

    fn start_compaction(
        &mut self,
        frame: &Frame,
        block: &Value,
        data: &str,
    ) -> Result<(), AiError> {
        let index = frame.index.ok_or_else(|| invalid_event(data))?;
        let content = match block.get("content") {
            Some(Value::String(text)) => Some(text.clone()),
            Some(Value::Null) => None,
            _ => return Err(invalid_event(data)),
        };
        self.compactions.insert(index, content);
        Ok(())
    }

    fn block_start(
        &mut self,
        frame: &Frame,
        data: &str,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let block = frame
            .content_block
            .as_ref()
            .filter(|block| block.is_object())
            .ok_or_else(|| invalid_event(data))?;
        let kind = block.get("type").and_then(Value::as_str).ok_or_else(|| invalid_event(data))?;
        if kind == "compaction" {
            return self.start_compaction(frame, block, data);
        }
        let is_result = RESULT_TYPES.iter().any(|(wire, _)| *wire == kind);
        if !BLOCK_TYPES.contains(&kind) && !is_result {
            return Ok(());
        }
        let fields = BlockFields::deserialize(block).map_err(|_| invalid_event(data))?;
        match kind {
            "tool_use" | "server_tool_use" => self.open_tool(frame, block, &fields, out),
            "text" => {
                self.open_text(frame.index, fields.text.as_deref(), out);
                Ok(())
            }
            "thinking" => {
                self.open_thinking(frame, &fields, out);
                Ok(())
            }
            "redacted_thinking" => {
                self.open_redacted(frame, &fields, out);
                Ok(())
            }
            _ => {
                self.open_result(&fields, block, kind, out);
                Ok(())
            }
        }
    }

    fn text_delta(&mut self, index: Option<u64>, text: Option<String>, out: &mut Vec<Event>) {
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return;
        };
        let id = text_id(index.unwrap_or(0));
        if self.lifecycle.has_text(&id) {
            self.lifecycle.text_delta(out, &id, &text, None);
        }
    }

    fn thinking_delta(
        &mut self,
        index: Option<u64>,
        thinking: Option<String>,
        out: &mut Vec<Event>,
    ) {
        let Some(thinking) = thinking.filter(|text| !text.is_empty()) else {
            return;
        };
        let id = reasoning_id(index.unwrap_or(0));
        if self.lifecycle.has_reasoning(&id) {
            self.lifecycle.reasoning_delta(out, &id, &thinking, None);
        }
    }

    fn signature_delta(&mut self, index: Option<u64>, signature: Option<String>) {
        let Some(signature) = signature else {
            return;
        };
        let index = index.unwrap_or(0);
        if !self.lifecycle.has_reasoning(&reasoning_id(index)) {
            return;
        }
        let streamed = self.signatures.get(&index).is_some_and(|known| known.streamed);
        if streamed {
            if let Some(known) = self.signatures.get_mut(&index) {
                known.value.push_str(&signature);
            }
        } else {
            self.signatures.insert(index, Signature { value: signature, streamed: true });
        }
    }

    fn json_delta(&mut self, index: Option<u64>, partial: Option<String>, out: &mut Vec<Event>) {
        let (Some(index), Some(text)) = (index, partial.filter(|text| !text.is_empty())) else {
            return;
        };
        if self.tools.append(out, &tool_key(index), &text) {
            self.lifecycle.start();
        }
    }

    fn compaction_delta(&mut self, index: Option<u64>, delta: &Value) -> Result<(), AiError> {
        let missing = || invalid_stream("Compaction delta is missing its block or content");
        let index =
            index.filter(|index| self.compactions.contains_key(index)).ok_or_else(missing)?;
        if delta.get("content").is_none() {
            return Err(missing());
        }
        let content = delta.get("content").and_then(Value::as_str).map(str::to_owned);
        self.compactions.insert(index, content);
        Ok(())
    }

    fn block_delta(
        &mut self,
        frame: &Frame,
        data: &str,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let delta = frame
            .delta
            .as_ref()
            .filter(|delta| delta.is_object())
            .ok_or_else(|| invalid_event(data))?;
        let kind = delta.get("type").and_then(Value::as_str);
        if kind.is_some_and(|kind| !DELTA_TYPES.contains(&kind)) {
            return Ok(());
        }
        let fields = StreamDelta::deserialize(delta).map_err(|_| invalid_event(data))?;
        match fields.kind.as_deref().unwrap_or_default() {
            "compaction_delta" => self.compaction_delta(frame.index, delta),
            "text_delta" => {
                self.text_delta(frame.index, fields.text, out);
                Ok(())
            }
            "thinking_delta" => {
                self.thinking_delta(frame.index, fields.thinking, out);
                Ok(())
            }
            "signature_delta" => {
                self.signature_delta(frame.index, fields.signature);
                Ok(())
            }
            "input_json_delta" => {
                self.json_delta(frame.index, fields.partial_json, out);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn block_stop(&mut self, frame: &Frame, out: &mut Vec<Event>) -> Result<(), AiError> {
        let Some(index) = frame.index else {
            return Ok(());
        };
        if let Some(content) = self.compactions.remove(&index) {
            out.push(Event::Compaction {
                provider: self.provider.clone(),
                id: None,
                encrypted: None,
                text: Some(content),
            });
            self.lifecycle.start();
            return Ok(());
        }
        let signature = self.signatures.remove(&index);
        let before = out.len();
        self.tools.finish(out, ROUTE, &tool_key(index), None)?;
        if out.len() > before {
            self.lifecycle.start();
            return Ok(());
        }
        self.lifecycle.text_end(out, &text_id(index), None, None);
        let metadata =
            signature.map(|known| native(&self.metadata, json!({ "signature": known.value })));
        self.lifecycle.reasoning_end(out, &reasoning_id(index), metadata, None);
        Ok(())
    }

    fn message_start(&mut self, frame: &Frame, value: &Value) {
        let Some(usage) = frame.message.as_ref().and_then(|message| message.usage.as_ref()) else {
            return;
        };
        let Some(raw) = value.pointer("/message/usage") else {
            return;
        };
        let mapped = usage::map(usage, raw, &self.metadata, None);
        self.usage = usage::merge(self.usage.take(), Some(mapped), &self.metadata);
    }

    fn message_delta(&mut self, frame: &Frame, value: &Value, data: &str) -> Result<(), AiError> {
        let delta = frame
            .delta
            .as_ref()
            .filter(|delta| delta.is_object())
            .and_then(|delta| StreamDelta::deserialize(delta).ok())
            .ok_or_else(|| invalid_event(data))?;
        if delta.stop_reason.as_deref() == Some("schema_enforcement_failed") {
            return Err(schema_failure(data));
        }
        if let (Some(usage), Some(raw)) = (frame.usage.as_ref(), value.get("usage")) {
            let mapped = usage::map(usage, raw, &self.metadata, Some(value));
            self.usage = usage::merge(self.usage.take(), Some(mapped), &self.metadata);
        }
        if let Some(reason) = delta.stop_reason {
            let previous = self.pending.take();
            self.pending = Some(self.pending_finish(
                reason,
                delta.stop_sequence,
                delta.stop_details,
                previous,
            ));
        }
        Ok(())
    }

    fn pending_finish(
        &self,
        reason: String,
        sequence: Option<String>,
        details: Option<StopDetails>,
        previous: Option<Pending>,
    ) -> Pending {
        let metadata = match sequence {
            Some(sequence) => Some(native(&self.metadata, json!({ "stopSequence": sequence }))),
            None => previous.and_then(|pending| pending.native),
        };
        let detail = details.and_then(|details| stop_detail(details.category, details.explanation));
        Pending { reason: map_finish_reason(&reason), raw: reason, detail, native: metadata }
    }

    fn message_stop(&mut self, out: &mut Vec<Event>) -> Result<(), AiError> {
        if !self.compactions.is_empty() {
            return Err(invalid_stream("Response ended with an incomplete compaction block"));
        }
        let before = out.len();
        self.tools.finish_all(out, ROUTE)?;
        if out.len() > before {
            self.lifecycle.start();
        }
        for (index, known) in &self.signatures {
            let metadata = native(&self.metadata, json!({ "signature": known.value }));
            self.lifecycle.reasoning_end(out, &reasoning_id(*index), Some(metadata), None);
        }
        let (reason, raw, detail, metadata) = match self.pending.take() {
            Some(pending) => (pending.reason, Some(pending.raw), pending.detail, pending.native),
            None => (FinishReason::Unknown, None, None, None),
        };
        self.lifecycle.finish(out, reason, raw, detail, self.usage.take(), metadata);
        self.finished = true;
        Ok(())
    }

    fn stream_error(&self, frame: &Frame, value: &Value) -> AiError {
        let kind = frame.error.as_ref().and_then(|error| error.kind.as_deref());
        let message = frame.error.as_ref().and_then(|error| error.message.as_deref());
        let text = provider_message(kind, message);
        stream_error(kind, &text, &value.to_string())
    }
}

impl Decoder for Stream {
    fn push(&mut self, data: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        let mut value: Value = serde_json::from_str(data).map_err(|_| invalid_event(data))?;
        tag_untyped(&mut value).ok_or_else(|| invalid_event(data))?;
        let frame = Frame::deserialize(&value).map_err(|_| invalid_event(data))?;
        if !SSE_EVENTS.contains(&frame.kind.as_str()) {
            return Ok(());
        }
        check_nested(&frame, data)?;
        match frame.kind.as_str() {
            "message_start" => {
                self.message_start(&frame, &value);
                Ok(())
            }
            "content_block_start" => self.block_start(&frame, data, out),
            "content_block_delta" => self.block_delta(&frame, data, out),
            "content_block_stop" => self.block_stop(&frame, out),
            "message_delta" => self.message_delta(&frame, &value, data),
            "message_stop" => self.message_stop(out),
            "error" => Err(self.stream_error(&frame, &value)),
            _ => Ok(()),
        }
    }

    fn halt(&mut self, _out: &mut Vec<Event>) -> Result<(), AiError> {
        if self.finished {
            return Ok(());
        }
        Err(AiError::new(ErrorKind::IncompleteStream, "The provider response ended unexpectedly."))
    }

    fn done(&self) -> bool {
        self.finished
    }
}

/// Frames without a `type`: an `error` envelope reads as an error, anything else is ignored.
/// Returns `None` when the frame is not an object.
fn tag_untyped(value: &mut Value) -> Option<()> {
    let object = value.as_object_mut()?;
    if !object.contains_key("type") {
        let has_error = object.get("error").is_some_and(|error| !error.is_null());
        let kind = if has_error { "error" } else { "ignored" };
        object.insert("type".to_owned(), json!(kind));
    }
    Some(())
}

/// Checks the nested block and delta of a frame the way the event as a whole is checked.
fn check_nested(frame: &Frame, data: &str) -> Result<(), AiError> {
    let block = frame.content_block.as_ref().filter(|_| frame.kind != "content_block_start");
    if let Some(block) = block {
        BlockFields::deserialize(block).map_err(|_| invalid_event(data))?;
    }
    let delta = frame.delta.as_ref().filter(|_| frame.kind != "content_block_delta");
    if delta.is_some_and(|delta| !delta.is_object() || StreamDelta::deserialize(delta).is_err()) {
        return Err(invalid_event(data));
    }
    Ok(())
}

/// The input a tool call starts with. An empty object means no input yet.
fn initial_input(input: Option<&Value>) -> String {
    match input {
        None => String::new(),
        Some(Value::Object(fields)) if fields.is_empty() => String::new(),
        Some(value) => value.to_string(),
    }
}

fn stop_detail(category: Option<String>, explanation: Option<String>) -> Option<String> {
    let explanation = explanation.filter(|text| !text.is_empty());
    let category = category.filter(|text| !text.is_empty());
    match (explanation, category) {
        (Some(explanation), Some(category)) => Some(format!("{explanation} ({category})")),
        (Some(explanation), None) => Some(explanation),
        (None, category) => category,
    }
}

fn map_finish_reason(reason: &str) -> FinishReason {
    match reason {
        "end_turn" | "stop_sequence" | "pause_turn" => FinishReason::Stop,
        "max_tokens" | "model_context_window_exceeded" => FinishReason::Length,
        "tool_use" => FinishReason::ToolCalls,
        "refusal" => FinishReason::ContentFilter,
        "schema_enforcement_failed" => FinishReason::Error,
        _ => FinishReason::Unknown,
    }
}

fn text_id(index: u64) -> String {
    format!("text-{index}")
}

fn reasoning_id(index: u64) -> String {
    format!("reasoning-{index}")
}

fn tool_key(index: u64) -> String {
    index.to_string()
}
