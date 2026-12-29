//! The streamed answer of Chat Completions: text, reasoning, tool calls and the finish.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value, json};

use super::failure;
use super::reasoning::{self, Detail};
use super::usage::map_usage;
use crate::error::{AiError, ErrorKind};
use crate::event::{Event, FinishReason, Usage};
use crate::protocol::Decoder;
use crate::protocols::freeform::{self, Custom};

use crate::stream::{Lifecycle, ToolStream, native};
use crate::types::Native;

const ROUTE: &str = "openai-chat";
const REASONING: &str = "reasoning-0";
const TEXT: &str = "text-0";

/// A tool call whose identity has not arrived yet.
#[derive(Default)]
struct Pending {
    id: Option<String>,
    name: Option<String>,
    input: String,
    extra: Option<Value>,
}

#[derive(Clone)]
struct Finish {
    reason: FinishReason,
    raw: Option<String>,
    detail: Option<String>,
}

/// One tool-call delta, as the stream sends it.
struct ToolDelta<'a> {
    id: Option<&'a str>,
    index: Option<u64>,
    name: Option<&'a str>,
    arguments: &'a str,
    custom_input: Option<&'a str>,
    extra: Option<&'a Value>,
}

pub struct OpenAiChatDecoder {
    key: String,
    /// Compatibility field the model declares for reasoning text.
    configured_field: Option<String>,
    require_finish: bool,
    tools: ToolStream,
    started: BTreeSet<u64>,
    pending: BTreeMap<u64, Pending>,
    custom_calls: BTreeSet<u64>,
    tool_events: Vec<Event>,
    usage: Option<Usage>,
    finish: Option<Finish>,
    lifecycle: Lifecycle,
    reasoning_field: Option<String>,
    reasoning_text_observed: bool,
    details: Vec<Detail>,
    details_observed: bool,
    opaque: Option<String>,
    reasoning_emitted: bool,
    latest_index: Option<u64>,
    next_index: u64,
    aliases: BTreeMap<u64, u64>,
    done: bool,
    /// Freeform tools of the request, whose raw text is read through their field.
    custom: HashMap<String, Custom>,
}

impl OpenAiChatDecoder {
    pub fn new(key: &str, configured_field: Option<&str>, require_finish: bool) -> Self {
        Self {
            key: key.to_owned(),
            configured_field: configured_field.map(str::to_owned),
            require_finish,
            tools: ToolStream::default(),
            started: BTreeSet::new(),
            pending: BTreeMap::new(),
            custom_calls: BTreeSet::new(),
            tool_events: Vec::new(),
            usage: None,
            finish: None,
            lifecycle: Lifecycle::default(),
            reasoning_field: configured_field.map(str::to_owned),
            reasoning_text_observed: false,
            details: Vec::new(),
            details_observed: false,
            opaque: None,
            reasoning_emitted: false,
            latest_index: None,
            next_index: 0,
            aliases: BTreeMap::new(),
            done: false,
            custom: HashMap::new(),
        }
    }

    /// Sets the freeform tools of the request.
    pub fn with_custom(mut self, custom: HashMap<String, Custom>) -> Self {
        self.custom = custom;
        self
    }

    fn step(&mut self, data: &str, event: &Value, out: &mut Vec<Event>) -> Result<(), AiError> {
        if let Some(error) = event.get("error").filter(|e| !e.is_null()) {
            return Err(stream_error(error, event, data));
        }
        let choice = event.get("choices").and_then(Value::as_array).and_then(|c| c.first());
        self.frame_usage(event, choice);
        let local_finish = self.frame_finish(data, event, choice)?;
        let delta = choice.and_then(|c| c.get("delta")).filter(|d| d.is_object());
        let tool_deltas: Vec<&Value> = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        if self.finish.is_some() && tool_deltas.iter().any(|t| has_tool_content(t)) {
            return Err(AiError::invalid_output(
                "OpenAI Chat received content after the finish reason",
                Some(data),
            ));
        }
        self.apply_reasoning(delta, &tool_deltas, out);
        if let Some(text) = str_field(delta, "content") {
            self.lifecycle.text_delta(out, TEXT, text, None);
        }
        if let Some(refusal) = str_field(delta, "refusal") {
            self.lifecycle.text_delta(out, TEXT, refusal, None);
            self.lifecycle.refused();
        }
        for (position, tool) in tool_deltas.iter().enumerate() {
            self.apply_tool_delta(out, data, position, tool_delta(tool), tool_deltas.len())?;
        }
        self.settle_finish(data, local_finish)
    }

    fn frame_usage(&mut self, event: &Value, choice: Option<&Value>) -> Option<Usage> {
        let from_event = event
            .get("usage")
            .filter(|u| !u.is_null())
            .and_then(|u| map_usage(u, &self.key, event));
        let from_choice = choice
            .and_then(|c| c.get("usage"))
            .filter(|u| !u.is_null())
            .and_then(|u| map_usage(u, &self.key, event));
        if let Some(usage) = from_event.or(from_choice) {
            self.usage = Some(usage);
        }
        self.usage.clone()
    }

    /// The finish of this frame, which a provider error reason turns into an error.
    fn frame_finish(
        &self,
        data: &str,
        event: &Value,
        choice: Option<&Value>,
    ) -> Result<Option<Finish>, AiError> {
        let Some(raw_reason) = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(Value::as_str)
            .filter(|r| !r.is_empty())
        else {
            return Ok(self.finish.clone());
        };
        let reason = map_finish(raw_reason, event, data)?;
        let raw = choice
            .and_then(|c| c.get("native_finish_reason"))
            .and_then(Value::as_str)
            .unwrap_or(raw_reason);
        let detail = (raw_reason == "content_filter").then(|| {
            let delta = choice.and_then(|c| c.get("delta"));
            content_filter_category(&[
                delta.and_then(|d| d.get("copilot_annotations")),
                choice.and_then(|c| c.get("content_filter_results")),
            ])
        });
        Ok(Some(Finish { reason, raw: Some(raw.to_owned()), detail: detail.flatten() }))
    }

    /// Reasoning text, details and opaque state of one delta, and the reasoning block they open.
    fn apply_reasoning(
        &mut self,
        delta: Option<&Value>,
        tool_deltas: &[&Value],
        out: &mut Vec<Event>,
    ) {
        let reasoning = reasoning_delta(delta, self.configured_field.as_deref());
        let field =
            self.reasoning_field.clone().or_else(|| reasoning.as_ref().map(|(f, _)| f.clone()));
        let text_observed = self.reasoning_text_observed || reasoning.is_some();
        let details: Option<Vec<Detail>> =
            delta.and_then(|d| d.get("reasoning_details")).and_then(Value::as_array).map(|items| {
                items
                    .iter()
                    .filter(|v| reasoning::is_known(v))
                    .filter_map(|v| v.as_object().cloned())
                    .collect()
            });
        if let Some(items) = &details {
            for detail in items {
                reasoning::append(&mut self.details, detail.clone());
            }
            self.details_observed = true;
        }
        let opaque =
            str_field(delta, "reasoning_opaque").map(str::to_owned).or_else(|| self.opaque.clone());
        let text = match (&details, &reasoning) {
            (Some(items), _) if !items.is_empty() => reasoning::display_text(items, text_observed)
                .or_else(|| reasoning.as_ref().map(|(_, t)| t.clone())),
            _ => reasoning.as_ref().map(|(_, t)| t.clone()),
        };
        let meta = reasoning_native(&self.key, field.as_deref(), None, None);
        if let Some(text) = text {
            self.lifecycle.reasoning_delta(out, REASONING, &text, Some(meta));
        } else if (self.details_observed || opaque.is_some())
            && !self.lifecycle.has_reasoning(REASONING)
            && (str_field(delta, "content").is_some()
                || str_field(delta, "refusal").is_some()
                || !tool_deltas.is_empty())
        {
            self.lifecycle.reasoning_start(out, REASONING, Some(meta));
        }
        self.reasoning_emitted = self.reasoning_emitted || self.lifecycle.has_reasoning(REASONING);
        self.reasoning_field = field;
        self.reasoning_text_observed = text_observed;
        self.opaque = opaque;
    }

    fn apply_tool_delta(
        &mut self,
        out: &mut Vec<Event>,
        data: &str,
        position: usize,
        tool: ToolDelta<'_>,
        count: usize,
    ) -> Result<(), AiError> {
        let (index, reused) = self.resolve_index(&tool, position, count);
        if let (true, Some(wire)) = (reused, tool.index) {
            self.aliases.insert(wire, index);
        }
        let pending = self.pending.remove(&index).unwrap_or_default();
        let (current_id, current_name) = self.started_identity(index);
        let id = current_id.or(pending.id.clone()).or(tool.id.map(str::to_owned));
        let name = current_name.or(pending.name.clone()).or(tool.name.map(str::to_owned));
        let opening = tool.custom_input.is_some() && self.custom_calls.insert(index);
        let fragment = match tool.custom_input {
            Some(raw) if opening => {
                freeform::stream_start(self.custom.get(name.as_deref().unwrap_or_default()), raw)
            }
            Some(raw) => freeform::stream_delta(raw),
            None => tool.arguments.to_owned(),
        };
        let text = format!("{}{}", pending.input, fragment);
        let extra = pending
            .extra
            .clone()
            .or_else(|| tool.extra.filter(|e| is_thought_signature(e)).cloned());
        self.latest_index = Some(index);
        self.next_index = self.next_index.max(index + 1);
        if !self.started.contains(&index) && (id.is_none() || name.is_none()) {
            self.pending.insert(index, Pending { id, name, input: text, extra });
            return Ok(());
        }
        let native = extra.map(|e| native(&self.key, json!({ "extraContent": e })));
        let before = out.len();
        let key = index.to_string();
        self.started.insert(index);
        self.tools
            .append_or_start(
                out,
                &key,
                id.as_deref(),
                name.as_deref(),
                &text,
                native,
                "OpenAI Chat tool call delta is missing id or name",
            )
            .map_err(|mut e| {
                e.body = Some(data.to_owned());
                e
            })?;
        if out.len() > before {
            self.lifecycle.start();
        }
        Ok(())
    }

    /// The stream index a delta belongs to: its own id first, then its wire index, then its position.
    fn resolve_index(&self, tool: &ToolDelta<'_>, position: usize, count: usize) -> (u64, bool) {
        let matched = tool.id.and_then(|id| self.index_by_id(id));
        let wire = tool.index.map(|i| self.aliases.get(&i).copied().unwrap_or(i));
        let occupant = wire.and_then(|w| self.occupant_id(w));
        let reused = tool.id.is_some() && occupant.is_some_and(|o| Some(o) != tool.id);
        let fallback =
            if count > 1 { position as u64 } else { self.latest_index.unwrap_or(position as u64) };
        let fallback_id = self.occupant_id(fallback);
        if reused {
            return (matched.unwrap_or(self.next_index), true);
        }
        let index = wire.or(matched).unwrap_or_else(|| match (tool.id, fallback_id) {
            (Some(id), Some(other)) if other != id => self.next_index,
            _ => fallback,
        });
        (index, false)
    }

    fn index_by_id(&self, id: &str) -> Option<u64> {
        self.started
            .iter()
            .copied()
            .find(|i| self.started_identity(*i).0.is_some_and(|x| x == id))
            .or_else(|| {
                self.pending.iter().find(|(_, p)| p.id.as_deref() == Some(id)).map(|(i, _)| *i)
            })
    }

    /// The id of the call at `index`: the started call's, else the pending one's.
    fn occupant_id(&self, index: u64) -> Option<&str> {
        if self.started.contains(&index) {
            return self
                .tools
                .get(&index.to_string())
                .map(|t| t.id.as_str())
                .filter(|s| !s.is_empty());
        }
        self.pending.get(&index).and_then(|p| p.id.as_deref())
    }

    fn started_identity(&self, index: u64) -> (Option<String>, Option<String>) {
        if !self.started.contains(&index) {
            return (None, None);
        }
        match self.tools.get(&index.to_string()) {
            Some(tool) => (
                Some(tool.id.clone()).filter(|s| !s.is_empty()),
                Some(tool.name.clone()).filter(|s| !s.is_empty()),
            ),
            None => (None, None),
        }
    }

    /// Ends the answer when this frame carries the finish reason.
    fn settle_finish(&mut self, data: &str, local: Option<Finish>) -> Result<(), AiError> {
        let incomplete = local.as_ref().is_some_and(|f| {
            matches!(f.reason, FinishReason::ContentFilter | FinishReason::Length)
        });
        let newly_finished = local.is_some() && !incomplete && self.finish.is_none();
        if newly_finished && !self.pending.is_empty() {
            return Err(AiError::invalid_output(
                "OpenAI Chat tool call delta is missing id or name",
                Some(data),
            ));
        }
        if newly_finished && !self.started.is_empty() {
            self.finish_tools()?;
        }
        if self.finish.is_none() {
            self.finish = local;
        }
        Ok(())
    }

    /// Closes every started call and keeps its events for the end of the answer.
    fn finish_tools(&mut self) -> Result<(), AiError> {
        let mut events = Vec::new();
        let keys: Vec<String> = self.custom_calls.iter().map(u64::to_string).collect();
        freeform::close(&mut events, &mut self.tools, &keys, &self.custom, &self.key, None);
        self.tools.finish_all(&mut events, ROUTE)?;
        self.started.clear();
        self.tool_events.extend(events);
        Ok(())
    }

    fn finish_events(&mut self, out: &mut Vec<Event>) -> Result<(), AiError> {
        if self.finish.is_none() && self.require_finish {
            return Err(AiError::new(
                ErrorKind::IncompleteStream,
                "OpenAI Chat stream ended without finish_reason",
            ));
        }
        if self.finish.is_none() && !self.started.is_empty() {
            self.finish_tools()?;
        }
        let tool_events = std::mem::take(&mut self.tool_events);
        let has_calls = !tool_events.is_empty();
        let (reason, raw, detail) = match &self.finish {
            Some(f) => {
                let reason = if f.reason == FinishReason::Stop && has_calls {
                    FinishReason::ToolCalls
                } else {
                    f.reason
                };
                (reason, f.raw.clone(), f.detail.clone())
            }
            None => {
                (if has_calls { FinishReason::ToolCalls } else { FinishReason::Stop }, None, None)
            }
        };
        let field = self.reasoning_field.clone();
        let details = self.details_observed.then(|| self.details.clone());
        let opaque = self.opaque.clone();
        if (self.details_observed || opaque.is_some()) && !self.reasoning_emitted {
            let meta = reasoning_native(&self.key, field.as_deref(), None, None);
            self.lifecycle.reasoning_start(out, REASONING, Some(meta));
        }
        let meta =
            reasoning_native(&self.key, field.as_deref(), details.as_deref(), opaque.as_deref());
        self.lifecycle.reasoning_end(out, REASONING, Some(meta), None);
        if has_calls {
            self.lifecycle.start();
        }
        out.extend(tool_events);
        let usage = self.usage.clone();
        self.lifecycle.finish(out, reason, raw, detail, usage, None);
        Ok(())
    }
}

impl Decoder for OpenAiChatDecoder {
    fn push(&mut self, data: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        if data == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let event: Value = serde_json::from_str(data).map_err(|_| {
            AiError::invalid_output("Invalid JSON in OpenAI Chat stream frame", Some(data))
        })?;
        self.step(data, &event, out)
    }

    fn halt(&mut self, out: &mut Vec<Event>) -> Result<(), AiError> {
        self.finish_events(out)
    }

    fn done(&self) -> bool {
        self.done
    }
}

fn stream_error(error: &Value, event: &Value, data: &str) -> AiError {
    let message =
        error.get("message").and_then(Value::as_str).unwrap_or("OpenAI Chat stream error");
    let status = error.get("code").and_then(Value::as_u64).and_then(|c| u16::try_from(c).ok());
    failure::classify(message, status, event, data)
}

fn map_finish(reason: &str, event: &Value, data: &str) -> Result<FinishReason, AiError> {
    let provider_error = |message: &str| {
        let mut error = AiError::new(ErrorKind::Provider, message);
        error.code = failure::provider_codes(event).into_iter().next();
        error.body = Some(data.to_owned());
        error
    };
    Ok(match reason {
        "error" => return Err(provider_error("Provider reported an error (finish_reason: error)")),
        "network_error" => {
            return Err(provider_error(
                "Provider reported a network error (finish_reason: network_error)",
            ));
        }
        "stop" | "end" => FinishReason::Stop,
        "length" | "model_context_window_exceeded" => FinishReason::Length,
        "content_filter" | "sensitive" => FinishReason::ContentFilter,
        "function_call" | "tool_calls" => FinishReason::ToolCalls,
        _ => FinishReason::Unknown,
    })
}

/// Reasoning text from the configured field, else the known field names, in that order.
fn reasoning_delta(delta: Option<&Value>, configured: Option<&str>) -> Option<(String, String)> {
    let delta = delta?;
    let fields = configured.into_iter().chain(["reasoning_content", "reasoning", "reasoning_text"]);
    fields.into_iter().find_map(|field| {
        delta
            .get(field)
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(|t| (field.to_owned(), t.to_owned()))
    })
}

fn reasoning_native(
    key: &str,
    field: Option<&str>,
    details: Option<&[Detail]>,
    opaque: Option<&str>,
) -> Native {
    let mut meta = Map::new();
    if let Some(field) = field {
        meta.insert("reasoningField".to_owned(), json!(field));
    }
    if let Some(details) = details {
        let items: Vec<Value> = details.iter().map(|d| Value::Object(d.clone())).collect();
        meta.insert("reasoningDetails".to_owned(), Value::Array(items));
    }
    if let Some(opaque) = opaque {
        meta.insert("reasoningOpaque".to_owned(), json!(opaque));
    }
    native(key, Value::Object(meta))
}

fn tool_delta(tool: &Value) -> ToolDelta<'_> {
    let function = tool.get("function");
    let custom = tool.get("custom").filter(|c| c.is_object());
    ToolDelta {
        id: str_field(Some(tool), "id").filter(|s| !s.is_empty()),
        index: tool.get("index").and_then(Value::as_u64),
        name: str_field(function, "name")
            .filter(|s| !s.is_empty())
            .or_else(|| str_field(custom, "name").filter(|s| !s.is_empty())),
        arguments: str_field(function, "arguments").unwrap_or(""),
        custom_input: custom.map(|c| str_field(Some(c), "input").unwrap_or("")),
        extra: tool.get("extra_content").filter(|e| !e.is_null()),
    }
}

fn has_tool_content(tool: &Value) -> bool {
    let tool = tool_delta(tool);
    tool.id.is_some()
        || tool.name.is_some()
        || !tool.arguments.is_empty()
        || tool.custom_input.is_some_and(|i| !i.is_empty())
}

fn str_field<'a>(object: Option<&'a Value>, key: &str) -> Option<&'a str> {
    object.and_then(|o| o.get(key)).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Gemini's thought signature: `google.thought_signature` as a string.
fn is_thought_signature(extra: &Value) -> bool {
    extra.get("google").and_then(|g| g.get("thought_signature")).is_some_and(Value::is_string)
}

/// A JSON string body without its quotes, escaped the way JavaScript's `JSON.stringify` writes it.
/// The filter that blocked a response, from maps keyed by filter name.
fn content_filter_category(sources: &[Option<&Value>]) -> Option<String> {
    sources.iter().flatten().find_map(|source| {
        source.as_object()?.iter().find_map(|(name, value)| {
            let blocked = match value.as_object() {
                Some(object) if object.contains_key("filtered") => {
                    object.get("filtered") == Some(&Value::Bool(true))
                }
                _ => truthy(value),
            };
            blocked.then(|| name.clone())
        })
    })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
