//! Bookkeeping every protocol decoder needs: open text and reasoning blocks, and tool
//! calls whose JSON input arrives in pieces.

use serde_json::{Map, Value};

use crate::error::AiError;
use crate::event::{Event, FinishReason, Usage};
use crate::types::Native;

/// `{ provider: fields }`, the shape provider data travels in.
pub fn native(provider: &str, fields: Value) -> Native {
    Map::from_iter([(provider.to_owned(), fields)])
}

/// Which blocks are open, so each gets one start and one end.
#[derive(Debug, Default)]
pub struct Lifecycle {
    text: Vec<String>,
    reasoning: Vec<String>,
    refused: bool,
    started: bool,
}

impl Lifecycle {
    pub fn started(&self) -> bool {
        self.started
    }

    /// Marks that the response has begun without opening a block.
    pub fn start(&mut self) {
        self.started = true;
    }

    /// A structured refusal: `finish` then reports `stop` as `content-filter`.
    pub fn refused(&mut self) {
        self.started = true;
        self.refused = true;
    }

    pub fn has_text(&self, id: &str) -> bool {
        self.text.iter().any(|open| open == id)
    }

    pub fn has_reasoning(&self, id: &str) -> bool {
        self.reasoning.iter().any(|open| open == id)
    }

    pub fn text_start(&mut self, out: &mut Vec<Event>, id: &str, native: Option<Native>) {
        if !self.has_text(id) {
            self.started = true;
            self.text.push(id.to_owned());
            out.push(Event::TextStart { id: id.to_owned(), native });
        }
    }

    pub fn text_delta(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        text: &str,
        native: Option<Native>,
    ) {
        self.text_start(out, id, None);
        out.push(Event::TextDelta { id: id.to_owned(), text: text.to_owned(), native });
    }

    pub fn text_end(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        native: Option<Native>,
        text: Option<String>,
    ) {
        let Some(at) = self.text.iter().position(|open| open == id) else {
            return;
        };
        self.text.remove(at);
        out.push(Event::TextEnd { id: id.to_owned(), text, native });
    }

    pub fn reasoning_start(&mut self, out: &mut Vec<Event>, id: &str, native: Option<Native>) {
        if !self.has_reasoning(id) {
            self.started = true;
            self.reasoning.push(id.to_owned());
            out.push(Event::ReasoningStart { id: id.to_owned(), native });
        }
    }

    /// The `native` value goes on the start too, when this delta opens the block.
    pub fn reasoning_delta(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        text: &str,
        native: Option<Native>,
    ) {
        if !self.has_reasoning(id) {
            self.reasoning_start(out, id, native.clone());
        }
        out.push(Event::ReasoningDelta { id: id.to_owned(), text: text.to_owned(), native });
    }

    pub fn reasoning_end(
        &mut self,
        out: &mut Vec<Event>,
        id: &str,
        native: Option<Native>,
        text: Option<String>,
    ) {
        let Some(at) = self.reasoning.iter().position(|open| open == id) else {
            return;
        };
        self.reasoning.remove(at);
        out.push(Event::ReasoningEnd { id: id.to_owned(), text, native });
    }

    /// Closes what is still open and ends the answer.
    pub fn finish(
        &mut self,
        out: &mut Vec<Event>,
        mut reason: FinishReason,
        mut raw: Option<String>,
        detail: Option<String>,
        usage: Option<Usage>,
        native: Option<Native>,
    ) {
        for id in self.reasoning.drain(..) {
            out.push(Event::ReasoningEnd { id, text: None, native: None });
        }
        for id in self.text.drain(..) {
            out.push(Event::TextEnd { id, text: None, native: None });
        }
        if self.refused && reason == FinishReason::Stop {
            reason = FinishReason::ContentFilter;
            raw = Some("refusal".to_owned());
        }
        out.push(Event::Finish { reason, detail, raw, usage: usage.map(Box::new), native });
        self.started = false;
        self.refused = false;
    }
}

/// One tool call still collecting its JSON input.
#[derive(Debug, Clone, Default)]
pub struct PendingTool {
    pub id: String,
    pub name: String,
    pub namespace: Option<String>,
    pub input: String,
    pub provider_executed: bool,
    pub native: Option<Native>,
}

impl PendingTool {
    fn executed_flag(&self) -> Option<bool> {
        self.provider_executed.then_some(true)
    }

    pub fn start_event(&self) -> Event {
        Event::ToolInputStart {
            id: self.id.clone(),
            name: self.name.clone(),
            namespace: self.namespace.clone(),
            provider_executed: self.executed_flag(),
            native: self.native.clone(),
        }
    }

    fn delta_event(&self, text: &str) -> Event {
        Event::ToolInputDelta {
            id: self.id.clone(),
            name: self.name.clone(),
            namespace: self.namespace.clone(),
            text: text.to_owned(),
        }
    }
}

/// Pending tool calls by the provider's own stream key, in arrival order.
#[derive(Debug, Default)]
pub struct ToolStream {
    tools: Vec<(String, PendingTool)>,
}

impl ToolStream {
    pub fn get(&self, key: &str) -> Option<&PendingTool> {
        self.tools.iter().find(|(k, _)| k == key).map(|(_, t)| t)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut PendingTool> {
        self.tools.iter_mut().find(|(k, _)| k == key).map(|(_, t)| t)
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Registers a call whose start arrived on its own. Emits nothing.
    pub fn start(&mut self, key: &str, tool: PendingTool) {
        match self.get_mut(key) {
            Some(current) => *current = tool,
            None => self.tools.push((key.to_owned(), tool)),
        }
    }

    /// Appends text to a started call. `false` when no call is open under `key`.
    pub fn append(&mut self, out: &mut Vec<Event>, key: &str, text: &str) -> bool {
        let Some(tool) = self.get_mut(key) else {
            return false;
        };
        if !text.is_empty() {
            tool.input.push_str(text);
            out.push(tool.delta_event(text));
        }
        true
    }

    /// Appends, opening the call on its first delta (OpenAI Chat style). Emits the input
    /// start when the call is new.
    // The arguments are the fields of one provider delta.
    #[allow(clippy::too_many_arguments)]
    pub fn append_or_start(
        &mut self,
        out: &mut Vec<Event>,
        key: &str,
        id: Option<&str>,
        name: Option<&str>,
        text: &str,
        native: Option<Native>,
        missing: &str,
    ) -> Result<(), AiError> {
        let non_empty = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_owned);
        if self.append(out, key, text) {
            return Ok(());
        }
        let (Some(id), Some(name)) = (non_empty(id), non_empty(name)) else {
            return Err(AiError::invalid_output(missing, None));
        };
        let tool =
            PendingTool { id, name, input: text.to_owned(), native, ..PendingTool::default() };
        out.push(tool.start_event());
        if !text.is_empty() {
            out.push(tool.delta_event(text));
        }
        self.tools.push((key.to_owned(), tool));
        Ok(())
    }

    /// Ends one call. `input` is the provider's authoritative value, when it sends one.
    pub fn finish(
        &mut self,
        out: &mut Vec<Event>,
        route: &str,
        key: &str,
        input: Option<&str>,
    ) -> Result<(), AiError> {
        let Some(at) = self.tools.iter().position(|(k, _)| k == key) else {
            return Ok(());
        };
        let (_, tool) = self.tools.remove(at);
        end_tool(out, route, tool, input)
    }

    pub fn finish_all(&mut self, out: &mut Vec<Event>, route: &str) -> Result<(), AiError> {
        for (_, tool) in self.tools.drain(..) {
            end_tool(out, route, tool, None)?;
        }
        Ok(())
    }
}

fn end_tool(
    out: &mut Vec<Event>,
    route: &str,
    tool: PendingTool,
    input: Option<&str>,
) -> Result<(), AiError> {
    out.push(Event::ToolInputEnd {
        id: tool.id.clone(),
        name: tool.name.clone(),
        namespace: tool.namespace.clone(),
        native: tool.native.clone(),
    });
    let raw = input.unwrap_or(&tool.input);
    let executed = tool.executed_flag();
    match parse_tool_input(route, &tool.name, raw) {
        Ok(input) => out.push(Event::ToolCall {
            id: tool.id,
            name: tool.name,
            namespace: tool.namespace,
            input,
            provider_executed: executed,
            native: tool.native,
        }),
        Err(error) if tool.provider_executed => return Err(error),
        Err(_) => out.push(Event::ToolInputError {
            raw: raw.to_owned(),
            id: tool.id,
            name: tool.name,
            namespace: tool.namespace,
        }),
    }
    Ok(())
}

/// Parses a finished tool input; empty text means `{}`.
pub fn parse_tool_input(route: &str, name: &str, raw: &str) -> Result<Value, AiError> {
    let text = if raw.is_empty() { "{}" } else { raw };
    serde_json::from_str(text).map_err(|_| {
        AiError::invalid_output(
            format!("Invalid JSON input for {route} tool call {name}"),
            Some(raw),
        )
    })
}

/// Best-effort value of an unfinished JSON object, for showing a tool call while it streams.
pub fn partial_input(raw: &str) -> Value {
    crate::http::partial_json::parse(raw).unwrap_or_else(|| Value::Object(Map::new()))
}
