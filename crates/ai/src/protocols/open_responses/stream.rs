//! The streamed answer of a Responses route: one decoder per request, fed one server-sent event at a time.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value, json};

use super::Flavor;
use super::failure::provider_failure;
use super::hosted;
use super::input::Phase;
use super::reasoning::ReasoningItem;
use super::usage::{content_filter_category, map_usage};
use crate::error::{AiError, ErrorKind};
use crate::event::{Event, FinishReason, Usage};
use crate::protocol::Decoder;
use crate::protocols::freeform::{self, Custom};
use crate::stream::{Lifecycle, PendingTool, ToolStream, native};
use crate::types::{Native, Request};

/// The decoder of one streamed Responses answer.
pub struct ResponsesDecoder {
    pub(super) flavor: Flavor,
    pub(super) provider: String,
    pub(super) key: String,
    pub(super) custom: HashMap<String, Custom>,
    pub(super) lifecycle: Lifecycle,
    /// The text blocks the lifecycle holds open, in the order they opened.
    open_texts: Vec<String>,
    /// The reasoning blocks the lifecycle holds open.
    open_reasoning: Vec<String>,
    /// Custom-tool calls still collecting their raw text.
    open_custom: Vec<String>,
    pub(super) tools: ToolStream,
    pub(super) has_function_call: bool,
    /// Item id by output index, as the output items were announced.
    pub(super) output_items: BTreeMap<u64, String>,
    pub(super) message: Option<OpenMessage>,
    pub(super) reasoning_items: BTreeMap<String, ReasoningItem>,
    completed_compactions: BTreeSet<String>,
    minted: u64,
    done: bool,
}

/// The assistant message currently streaming.
#[derive(Debug, Clone)]
pub struct OpenMessage {
    pub id: String,
    pub phase: Option<Phase>,
}

/// The `type` of an event, or an empty string when it is missing.
pub fn kind_of(event: &Value) -> &str {
    event.get("type").and_then(Value::as_str).unwrap_or_default()
}

fn is_terminal(kind: &str) -> bool {
    matches!(kind, "error" | "response.completed" | "response.incomplete" | "response.failed")
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn index_of(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

/// The id of the item an event is about; an event without one is malformed.
fn require_item(event: &Value) -> Result<&str, AiError> {
    str_of(event, "item_id").ok_or_else(|| {
        AiError::invalid_output(format!("{} is missing item_id", kind_of(event)), None)
    })
}

impl ResponsesDecoder {
    pub fn new(request: &Request, flavor: Flavor) -> Self {
        Self {
            flavor,
            provider: request.model.provider.clone(),
            key: request.model.metadata_key().to_owned(),
            custom: freeform::from_request(request),
            lifecycle: Lifecycle::default(),
            open_texts: Vec::new(),
            open_reasoning: Vec::new(),
            open_custom: Vec::new(),
            tools: ToolStream::default(),
            has_function_call: false,
            output_items: BTreeMap::new(),
            message: None,
            reasoning_items: BTreeMap::new(),
            completed_compactions: BTreeSet::new(),
            minted: 0,
            done: false,
        }
    }

    /// The provider data under this route's key.
    pub(super) fn native(&self, fields: Value) -> Native {
        native(&self.key, fields)
    }

    /// Opens a text block unless it is open.
    fn open_text(&mut self, out: &mut Vec<Event>, id: &str, native: Option<Native>) {
        if !self.open_texts.iter().any(|open| open == id) {
            self.open_texts.push(id.to_owned());
        }
        self.lifecycle.text_start(out, id, native);
    }

    fn delta_text(&mut self, out: &mut Vec<Event>, id: &str, text: &str) {
        self.open_text(out, id, None);
        self.lifecycle.text_delta(out, id, text, None);
    }

    fn close_text(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        native: Option<Native>,
        text: Option<String>,
    ) {
        self.open_texts.retain(|open| open != id);
        self.lifecycle.text_end(out, id, native, text);
    }

    pub(super) fn open_reasoning(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        native: Option<Native>,
    ) {
        if !self.open_reasoning.iter().any(|open| open == id) {
            self.open_reasoning.push(id.to_owned());
        }
        self.lifecycle.reasoning_start(out, id, native);
    }

    pub(super) fn delta_reasoning(&mut self, out: &mut Vec<Event>, id: &str, text: &str) {
        if !self.open_reasoning.iter().any(|open| open == id) {
            self.open_reasoning.push(id.to_owned());
        }
        self.lifecycle.reasoning_delta(out, id, text, None);
    }

    pub(super) fn close_reasoning(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        native: Option<Native>,
        text: Option<String>,
    ) {
        self.open_reasoning.retain(|open| open != id);
        self.lifecycle.reasoning_end(out, id, native, text);
    }

    /// The id an output item keeps: the one its output slot already has, its own, or a minted one.
    fn resolve_item(&mut self, mut item: Value, index: Option<u64>) -> Value {
        let registered = index.and_then(|i| self.output_items.get(&i)).cloned();
        let own = str_of(&item, "id").map(str::to_owned);
        let id = match (registered, own) {
            (Some(id), _) => id,
            (None, Some(own)) => own,
            (None, None) => self.mint_id(str_of(&item, "type").unwrap_or_default()),
        };
        item["id"] = json!(id);
        item
    }

    fn mint_id(&mut self, kind: &str) -> String {
        self.minted += 1;
        let prefix = match kind {
            "message" => "msg",
            "reasoning" => "rs",
            "function_call" => "fc",
            "custom_tool_call" => "ctc",
            "compaction" => "cmp",
            _ => "item",
        };
        format!("{prefix}_{:032x}", self.minted)
    }

    /// Output items and their ids are settled before the parser reads them.
    fn normalize(&mut self, mut event: Value) -> Value {
        let index = index_of(&event, "output_index");
        if let Some(item_id) = str_of(&event, "item_id").map(str::to_owned) {
            let resolved =
                index.and_then(|i| self.output_items.get(&i)).cloned().unwrap_or(item_id);
            event["item_id"] = json!(resolved);
        }
        if let Some(item) = event.get_mut("item").filter(|item| item.is_object()).map(Value::take) {
            let resolved = self.resolve_item(item, index);
            event["item"] = resolved;
        }
        event
    }

    fn step(&mut self, event: &Value, out: &mut Vec<Event>) -> Result<(), AiError> {
        let kind = kind_of(event);
        match kind {
            "response.output_text.delta" => {
                let id = require_item(event)?;
                self.text_delta(out, id, str_of(event, "delta"));
            }
            "response.output_text.done" => {
                let id = require_item(event)?;
                self.text_done(out, id, str_of(event, "text"));
            }
            "response.refusal.delta" | "response.refusal.done" => self.refusal(event, kind, out)?,
            "response.reasoning.delta"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_text.delta"
            | "response.reasoning.done"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_text.done" => {
                let id = require_item(event)?;
                self.reasoning_text_event(event, id, out);
            }
            "response.reasoning_summary_part.added" => {
                let id = require_item(event)?;
                if let Some(index) = index_of(event, "summary_index") {
                    self.start_summary_part(id, index, out);
                }
            }
            "response.reasoning_summary_part.done" => {
                let id = require_item(event)?;
                if let Some(index) = index_of(event, "summary_index") {
                    self.summary_part_done(id, index);
                }
            }
            "response.output_item.added" => self.output_item_added(event, kind, out)?,
            "response.function_call_arguments.delta" => {
                let id = require_item(event)?;
                self.arguments(id, None, str_of(event, "delta"), out);
            }
            "response.function_call_arguments.done" => {
                let id = require_item(event)?;
                if let Some(arguments) = str_of(event, "arguments") {
                    self.arguments(id, Some(arguments), None, out);
                }
            }
            "response.custom_tool_call_input.delta" => {
                let id = require_item(event)?;
                let raw = str_of(event, "delta").unwrap_or_default();
                self.arguments(id, None, Some(&freeform::stream_delta(raw)), out);
            }
            "response.output_item.done" => self.output_item_done_event(event, out)?,
            "response.completed" | "response.incomplete" => self.finish_response(event, out)?,
            "response.failed" => {
                return Err(provider_failure(
                    event,
                    &format!("{} response failed", self.flavor.name()),
                ));
            }
            "error" => {
                return Err(provider_failure(
                    event,
                    &format!("{} stream error", self.flavor.name()),
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn text_delta(&mut self, out: &mut Vec<Event>, id: &str, delta: Option<&str>) {
        let Some(delta) = delta.filter(|d| !d.is_empty()) else {
            return;
        };
        let Some(message) = self.message.clone().filter(|m| m.id == id) else {
            return;
        };
        let native = self.native(message_fields(id, message.phase));
        self.open_text(out, id, Some(native));
        self.delta_text(out, id, delta);
    }

    fn text_done(&mut self, out: &mut Vec<Event>, id: &str, text: Option<&str>) {
        if self.message.as_ref().is_some_and(|m| m.id == id) {
            if self.open_texts.iter().any(|open| open == id) || text.is_none() {
                return;
            }
            self.text_delta(out, id, text);
            return;
        }
        self.close_text(out, id, None, None);
    }

    fn refusal(&mut self, event: &Value, kind: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        let value = if kind == "response.refusal.delta" {
            str_of(event, "delta")
        } else {
            str_of(event, "refusal")
        };
        let (Some(id), Some(value)) = (str_of(event, "item_id"), value) else {
            return Err(AiError::invalid_output(format!("{kind} is malformed"), None));
        };
        let active = self.message.as_ref().is_some_and(|m| m.id == id);
        if active && !value.is_empty() {
            self.lifecycle.refused();
        }
        if kind == "response.refusal.delta" {
            self.text_delta(out, id, Some(value));
        } else {
            self.text_done(out, id, Some(value));
        }
        Ok(())
    }

    fn output_item_added(
        &mut self,
        event: &Value,
        kind: &str,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let item = event.get("item").filter(|i| i.is_object());
        let item_kind = item.map(kind_of_item).unwrap_or_default();
        if item_kind == "reasoning" {
            let id = item.and_then(|i| str_of(i, "id")).unwrap_or_default();
            if !self.reasoning_items.contains_key(id) && !self.open_reasoning.is_empty() {
                return Err(AiError::invalid_output(
                    format!("{kind} started reasoning before the previous item ended"),
                    None,
                ));
            }
        }
        if let (Some(index), Some(item)) = (index_of(event, "output_index"), item)
            && let Some(id) = str_of(item, "id")
        {
            self.output_items.insert(index, id.to_owned());
        }
        let Some(item) = item else {
            return Ok(());
        };
        self.item_added(item, out);
        Ok(())
    }

    /// The start of an output item: a message opens its text, a reasoning item its summary, a call its input.
    fn item_added(&mut self, item: &Value, out: &mut Vec<Event>) {
        match kind_of_item(item) {
            "message" => self.message_added(item, out),
            "reasoning" => self.reasoning_added(item, out),
            kind @ ("function_call" | "custom_tool_call") => {
                self.call_added(item, kind == "custom_tool_call", out)
            }
            _ => {}
        }
    }

    fn message_added(&mut self, item: &Value, out: &mut Vec<Event>) {
        let Some(id) = str_of(item, "id") else {
            return;
        };
        let phase = item.get("phase").and_then(Phase::parse);
        let open: Vec<String> =
            self.open_texts.iter().filter(|open| open.as_str() != id).cloned().collect();
        for text_id in open {
            let open_phase =
                self.message.as_ref().filter(|m| m.id == text_id).and_then(|m| m.phase);
            let native = self.native(message_fields(&text_id, open_phase));
            self.close_text(out, &text_id, Some(native), None);
        }
        let previous = self.message.as_ref().filter(|m| m.id == id).and_then(|m| m.phase);
        let phase = if phase.is_none() { previous } else { phase };
        self.message = Some(OpenMessage { id: id.to_owned(), phase });
    }

    fn call_added(&mut self, item: &Value, custom: bool, out: &mut Vec<Event>) {
        let Some(call_id) = str_of(item, "call_id").filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(id) = str_of(item, "id") else {
            return;
        };
        if self.tools.get(id).is_some() {
            return;
        }
        let name = str_of(item, "name").unwrap_or_default().to_owned();
        let namespace = str_of(item, "namespace").map(str::to_owned);
        let native = self.call_native(id, custom, item.get("async") == Some(&Value::Bool(true)));
        let arguments = if custom {
            String::new()
        } else {
            str_of(item, "arguments").unwrap_or_default().to_owned()
        };
        self.lifecycle.start();
        let tool = PendingTool {
            id: call_id.to_owned(),
            name: name.clone(),
            namespace: namespace.clone(),
            input: arguments,
            provider_executed: false,
            native: Some(native.clone()),
        };
        out.push(tool.start_event());
        self.tools.start(id, tool);
        if custom {
            self.open_custom.push(id.to_owned());
            let raw = str_of(item, "input").unwrap_or_default();
            let start = freeform::stream_start(self.custom.get(&name), raw);
            self.tools.append(out, id, &start);
        }
    }

    /// The provider data of a call: its item id, its kind, and whether it runs asynchronously.
    fn call_native(&self, id: &str, custom: bool, is_async: bool) -> Native {
        let mut fields = freeform::metadata(id, custom);
        if is_async {
            fields["async"] = json!(true);
        }
        self.native(fields)
    }

    /// Raw text or JSON-argument fragments of a call.
    fn arguments(
        &mut self,
        id: &str,
        final_args: Option<&str>,
        delta: Option<&str>,
        out: &mut Vec<Event>,
    ) {
        let Some((input_len, prefix)) = self
            .tools
            .get(id)
            .map(|t| (t.input.len(), final_args.map(|f| f.starts_with(&t.input))))
        else {
            return;
        };
        let text = match (final_args, prefix) {
            (Some(final_args), Some(false)) => {
                if let Some(tool) = self.tools.get_mut(id) {
                    tool.input = final_args.to_owned();
                }
                return;
            }
            (Some(final_args), _) => final_args.get(input_len..).unwrap_or_default(),
            (None, _) => delta.unwrap_or_default(),
        };
        if text.is_empty() {
            return;
        }
        self.lifecycle.start();
        self.tools.append(out, id, text);
    }

    fn output_item_done_event(
        &mut self,
        event: &Value,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let Some(item) = event.get("item").filter(|i| i.is_object()) else {
            return Ok(());
        };
        // Only the OpenAI flavor runs hosted tools; the baseline ignores their items.
        if let Some(hosted_item) = hosted::definition(self.flavor, kind_of_item(item)) {
            let native = self.native(json!({ "itemId": str_of(item, "id").unwrap_or_default() }));
            out.extend(hosted::on_done(item, hosted_item, &native)?);
            self.lifecycle.start();
            return Ok(());
        }
        self.output_item_done(item, out)
    }

    /// The end of an output item: compaction state, message text, a call's input or reasoning.
    fn output_item_done(&mut self, item: &Value, out: &mut Vec<Event>) -> Result<(), AiError> {
        match kind_of_item(item) {
            "compaction" => self.compaction_done(item, out),
            "message" => {
                self.message_done(item, out);
                Ok(())
            }
            kind @ ("function_call" | "custom_tool_call") => {
                self.call_done(item, kind == "custom_tool_call", out)
            }
            "reasoning" => {
                self.reasoning_done(item, out);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn compaction_done(&mut self, item: &Value, out: &mut Vec<Event>) -> Result<(), AiError> {
        let Some(encrypted) = str_of(item, "encrypted_content") else {
            return Err(AiError::invalid_output(
                "Compaction output is missing its encrypted content",
                None,
            ));
        };
        let id = str_of(item, "id").unwrap_or_default().to_owned();
        if self.completed_compactions.contains(&id) {
            return Ok(());
        }
        self.lifecycle.start();
        out.push(Event::Compaction {
            provider: self.provider.clone(),
            id: Some(id.clone()),
            encrypted: Some(encrypted.to_owned()),
            text: None,
        });
        self.completed_compactions.insert(id);
        Ok(())
    }

    fn message_done(&mut self, item: &Value, out: &mut Vec<Event>) {
        let id = str_of(item, "id").unwrap_or_default().to_owned();
        let active = self.message.as_ref().is_some_and(|m| m.id == id);
        let item_phase = item.get("phase").and_then(Phase::parse);
        let phase = match item_phase {
            None if active => self.message.as_ref().and_then(|m| m.phase),
            other => other,
        };
        let mut texts: Vec<&str> = Vec::new();
        let mut refused = false;
        for part in
            item.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
        {
            match str_of(part, "type") {
                Some("output_text") => texts.extend(str_of(part, "text")),
                Some("refusal") => {
                    if let Some(refusal) = str_of(part, "refusal") {
                        refused = refused || !refusal.is_empty();
                        texts.push(refusal);
                    }
                }
                _ => {}
            }
        }
        let text = (!texts.is_empty()).then(|| texts.concat());
        let native = self.native(message_fields(&id, phase));
        if refused {
            self.lifecycle.refused();
        }
        if text.as_deref().is_some_and(|t| !t.is_empty()) {
            self.open_text(out, &id, Some(native.clone()));
        }
        self.close_text(out, &id, Some(native), text);
        if active {
            self.message = None;
        }
    }

    fn call_done(
        &mut self,
        item: &Value,
        custom: bool,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let (Some(call_id), Some(name), Some(id)) =
            (str_of(item, "call_id"), str_of(item, "name"), str_of(item, "id"))
        else {
            return Ok(());
        };
        if call_id.is_empty() || name.is_empty() {
            return Ok(());
        }
        let id = id.to_owned();
        let native = self.call_native(&id, custom, item.get("async") == Some(&Value::Bool(true)));
        let registered = self.tools.get(&id).is_some();
        if !registered {
            let tool = PendingTool {
                id: call_id.to_owned(),
                name: name.to_owned(),
                namespace: str_of(item, "namespace").map(str::to_owned),
                input: String::new(),
                provider_executed: false,
                native: Some(native.clone()),
            };
            self.tools.start(&id, tool);
        }
        let mut finished = Vec::new();
        if custom {
            let raw = str_of(item, "input").unwrap_or_default();
            let keys = vec![id.clone()];
            freeform::close(
                &mut finished,
                &mut self.tools,
                &keys,
                &self.custom,
                &self.key,
                Some(raw),
            );
            self.open_custom.retain(|open| *open != id);
        }
        let arguments = if custom { None } else { str_of(item, "arguments") };
        self.tools.finish(&mut finished, self.flavor.route_id(), &id, arguments)?;
        if !registered && !finished.is_empty() {
            out.push(Event::ToolInputStart {
                id: call_id.to_owned(),
                name: name.to_owned(),
                namespace: str_of(item, "namespace").map(str::to_owned),
                provider_executed: None,
                native: Some(native),
            });
        }
        if !finished.is_empty() {
            self.lifecycle.start();
        }
        self.has_function_call = self.has_function_call || finished.iter().any(is_call_outcome);
        out.extend(finished);
        Ok(())
    }

    /// The response's end: open calls and summaries close, then the finish event with its usage.
    fn finish_response(&mut self, event: &Value, out: &mut Vec<Event>) -> Result<(), AiError> {
        let response = event.get("response").filter(|r| r.is_object());
        if kind_of(event) == "response.completed" {
            self.recover_output(response, out)?;
            let custom_keys = std::mem::take(&mut self.open_custom);
            let mut opened = Vec::new();
            freeform::close(
                &mut opened,
                &mut self.tools,
                &custom_keys,
                &self.custom,
                &self.key,
                None,
            );
            let mut pending = Vec::new();
            self.tools.finish_all(&mut pending, self.flavor.route_id())?;
            self.has_function_call = self.has_function_call || pending.iter().any(is_call_outcome);
            out.extend(opened);
            out.extend(pending);
        }
        self.reconcile_reasoning(out);
        let reason = map_finish_reason(event, self.has_function_call);
        let raw = response
            .and_then(|r| r.get("incomplete_details"))
            .and_then(|d| str_of(d, "reason"))
            .map(str::to_owned);
        let detail = (reason == FinishReason::ContentFilter)
            .then(|| response.and_then(|r| content_filter_category(r.get("content_filters"))))
            .flatten();
        let usage: Option<Usage> = response.and_then(|r| r.get("usage")).and_then(|usage| {
            map_usage(usage, &self.key, &[event, response.unwrap_or(&Value::Null)])
        });
        let native = response.and_then(|r| self.response_native(r));
        self.lifecycle.finish(out, reason, raw, detail, usage, native);
        self.open_texts.clear();
        self.open_reasoning.clear();
        Ok(())
    }

    /// The response's id and service tier, kept when the id or a non-empty tier is present.
    fn response_native(&self, response: &Value) -> Option<Native> {
        let id = response.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());
        let tier = response.get("service_tier");
        let tier_set =
            tier.is_some_and(|t| t.as_str().is_none_or(|s| !s.is_empty()) && !t.is_null());
        if id.is_none() && !tier_set {
            return None;
        }
        let mut fields = Map::new();
        if let Some(id) = id {
            fields.insert("responseId".to_owned(), json!(id));
        }
        if let Some(tier) = tier {
            fields.insert("serviceTier".to_owned(), tier.clone());
        }
        Some(self.native(Value::Object(fields)))
    }

    /// Output items a completed response lists, which an interrupted stream may not have sent.
    fn recover_output(
        &mut self,
        response: Option<&Value>,
        out: &mut Vec<Event>,
    ) -> Result<(), AiError> {
        let items: Vec<Value> = response
            .and_then(|r| r.get("output"))
            .and_then(Value::as_array)
            .map(|list| list.to_vec())
            .unwrap_or_default();
        for (index, item) in items.into_iter().enumerate() {
            let item = self.resolve_item(item, Some(index as u64));
            let kind = kind_of_item(&item);
            if kind == "compaction"
                && self.lifecycle.started()
                && !self.completed_compactions.contains(str_of(&item, "id").unwrap_or_default())
            {
                return Err(AiError::invalid_output(
                    "Cannot recover a compaction checkpoint after output has been emitted",
                    None,
                ));
            }
            let id = str_of(&item, "id").unwrap_or_default();
            let recoverable = kind == "compaction"
                || (matches!(kind, "function_call" | "custom_tool_call")
                    && self.tools.get(id).is_some());
            if recoverable {
                self.output_item_done(&item, out)?;
            }
        }
        Ok(())
    }
}

impl Decoder for ResponsesDecoder {
    fn push(&mut self, data: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        let frame: Value = serde_json::from_str(data).map_err(|_| {
            AiError::invalid_output(
                format!("{} stream event is not JSON", self.flavor.name()),
                Some(data),
            )
        })?;
        // Frames without a type are keep-alives the gateway injects; they carry nothing to decode.
        let Some(_) = frame.get("type") else {
            return Ok(());
        };
        let kind = kind_of(&frame).to_owned();
        if is_terminal(&kind) {
            self.done = true;
        }
        let event = self.normalize(frame);
        self.step(&event, out)
    }

    fn halt(&mut self, _out: &mut Vec<Event>) -> Result<(), AiError> {
        if self.done {
            return Ok(());
        }
        Err(AiError::new(
            ErrorKind::IncompleteStream,
            format!("{} stream ended before its terminal event", self.flavor.name()),
        ))
    }

    fn done(&self) -> bool {
        self.done
    }
}

/// The `native` fields of an assistant message's text: its item id and phase, when it has one.
fn message_fields(id: &str, phase: Option<Phase>) -> Value {
    match phase {
        None => json!({ "itemId": id }),
        Some(phase) => json!({ "itemId": id, "phase": phase.json() }),
    }
}

fn kind_of_item(item: &Value) -> &str {
    str_of(item, "type").unwrap_or_default()
}

/// Whether a finished event is a call: a tool call or a tool input that could not be parsed.
fn is_call_outcome(event: &Event) -> bool {
    matches!(event, Event::ToolCall { .. } | Event::ToolInputError { .. })
}

/// The finish reason a response's end maps to.
fn map_finish_reason(event: &Value, has_function_call: bool) -> FinishReason {
    let reason = event
        .get("response")
        .and_then(|r| r.get("incomplete_details"))
        .and_then(|d| str_of(d, "reason"));
    match reason {
        None if has_function_call => FinishReason::ToolCalls,
        None if kind_of(event) == "response.incomplete" => FinishReason::Unknown,
        None => FinishReason::Stop,
        Some("max_output_tokens") => FinishReason::Length,
        Some("content_filter") => FinishReason::ContentFilter,
        Some("reasoning_deadline_exceeded") if has_function_call => FinishReason::ToolCalls,
        Some("reasoning_deadline_exceeded") => FinishReason::Stop,
        Some(_) if has_function_call => FinishReason::ToolCalls,
        Some(_) => FinishReason::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn finished(reason: Option<&str>) -> Value {
        match reason {
            Some(reason) => json!({ "response": { "incomplete_details": { "reason": reason } } }),
            None => json!({ "response": {} }),
        }
    }

    #[test]
    fn a_plain_completion_stops_unless_it_called_a_tool() {
        assert_eq!(map_finish_reason(&finished(None), false), FinishReason::Stop);
        assert_eq!(map_finish_reason(&finished(None), true), FinishReason::ToolCalls);
    }

    #[test]
    fn token_and_filter_limits_map_to_their_reasons() {
        assert_eq!(
            map_finish_reason(&finished(Some("max_output_tokens")), false),
            FinishReason::Length
        );
        assert_eq!(
            map_finish_reason(&finished(Some("content_filter")), false),
            FinishReason::ContentFilter
        );
    }

    #[test]
    fn a_reasoning_deadline_stops_unless_a_tool_call_is_pending() {
        assert_eq!(
            map_finish_reason(&finished(Some("reasoning_deadline_exceeded")), false),
            FinishReason::Stop
        );
        assert_eq!(
            map_finish_reason(&finished(Some("reasoning_deadline_exceeded")), true),
            FinishReason::ToolCalls
        );
    }

    #[test]
    fn an_unknown_incomplete_reason_is_unknown() {
        assert_eq!(
            map_finish_reason(&finished(Some("something_new")), false),
            FinishReason::Unknown
        );
    }
}
