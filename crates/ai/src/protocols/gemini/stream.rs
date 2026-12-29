//! The Gemini stream state machine: each frame becomes text, reasoning, tool calls, media and,
//! at the end, the finish with its usage.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::finish::{is_recoverable, map_finish_reason, terminal_reason};
use super::frame::{self, Frame, Object};
use super::ids::fresh_call_id;
use super::media::base64_asset;
use super::part::{self, Part};
use super::usage::map_usage;
use crate::error::{AiError, ErrorKind};
use crate::event::{Event, FinishReason};
use crate::http::classify::{Failure, classify};
use crate::http::provider_body::reported_code;
use crate::protocol::Decoder;
use crate::stream::{Lifecycle, native};
use crate::types::{Native, Request};

const DEFAULT_ERROR: &str = "Gemini provider error";

pub struct GeminiDecoder {
    route: String,
    metadata_key: String,
    lifecycle: Lifecycle,
    state: State,
}

#[derive(Default)]
struct State {
    finish_reason: Option<String>,
    has_tool_calls: bool,
    prompt_feedback: Option<Object>,
    usage: Option<Object>,
    reasoning_id: Option<String>,
    reasoning_signature: Option<String>,
    text_id: Option<String>,
    text_signature: Option<String>,
    next_reasoning: u64,
    next_text: u64,
    call_ids: HashSet<String>,
}

impl GeminiDecoder {
    pub fn new(request: &Request) -> Self {
        Self {
            route: request.model.route(),
            metadata_key: request.model.metadata_key().to_owned(),
            lifecycle: Lifecycle::default(),
            state: State::default(),
        }
    }

    fn provider_error(&self, error: &Object, data: &str) -> AiError {
        let message = non_empty(error.get("message"))
            .or_else(|| non_empty(error.get("status")))
            .unwrap_or(DEFAULT_ERROR);
        let status =
            error.get("code").and_then(Value::as_u64).and_then(|code| u16::try_from(code).ok());
        classify(Failure {
            message: message.to_owned(),
            status,
            raw_body: Some(data.to_owned()),
            ..Failure::default()
        })
    }

    /// The fields a frame updates, each only when the frame carries it.
    fn remember(
        &mut self,
        prompt_feedback: Option<Object>,
        usage: Option<Object>,
        finish: Option<String>,
    ) {
        if prompt_feedback.is_some() {
            self.state.prompt_feedback = prompt_feedback;
        }
        if usage.is_some() {
            self.state.usage = usage;
        }
        if finish.is_some() {
            self.state.finish_reason = finish;
        }
    }

    fn apply(&mut self, values: &[Value], data: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        let mut parts = Vec::with_capacity(values.len());
        for value in values {
            if let Some(part) = part::decode(value, &self.route, data)? {
                parts.push(part);
            }
        }
        for part in parts {
            self.apply_part(part, out);
        }
        Ok(())
    }

    fn apply_part(&mut self, part: Part, out: &mut Vec<Event>) {
        match part {
            Part::Text { text, thought, signature } => {
                self.apply_text(&text, thought, signature, out)
            }
            Part::Inline { mime_type, data, signature } => {
                self.lifecycle.start();
                let native = self.signed(signature);
                out.push(Event::Media { media: base64_asset(&mime_type, &data), native });
            }
            Part::Call { id, name, args, signature } => {
                self.apply_call(id, name, args.unwrap_or_else(|| json!({})), signature, out);
            }
            Part::Ignored => {}
        }
    }

    /// A signature on a thought belongs to the reasoning block; on visible text, to the text.
    fn apply_text(
        &mut self,
        text: &str,
        thought: bool,
        signature: Option<String>,
        out: &mut Vec<Event>,
    ) {
        if let Some(signature) = &signature {
            if thought {
                self.state.reasoning_signature = Some(signature.clone());
            } else {
                self.state.text_signature = Some(signature.clone());
            }
        }
        if text.is_empty() {
            return;
        }
        if thought {
            self.end_text(out);
            let id = self.open_reasoning();
            let native = self.signed(signature);
            self.lifecycle.reasoning_delta(out, &id, text, native);
        } else {
            self.end_reasoning(out);
            let id = self.open_text();
            let signature = self.state.text_signature.take();
            let native = self.signed(signature);
            self.lifecycle.text_delta(out, &id, text, native);
        }
    }

    fn apply_call(
        &mut self,
        supplied: Option<String>,
        name: String,
        input: Value,
        signature: Option<String>,
        out: &mut Vec<Event>,
    ) {
        // A repeated supplier id would replay as two identical calls, so only the first keeps it.
        let duplicate = match &supplied {
            Some(id) => !self.state.call_ids.insert(id.clone()),
            None => false,
        };
        let id = match supplied {
            Some(id) if !duplicate => id,
            _ => fresh_call_id(),
        };
        self.end_reasoning(out);
        self.end_text(out);
        self.lifecycle.start();
        let native = self.signed(signature);
        out.push(Event::ToolCall {
            id,
            name,
            namespace: None,
            input,
            provider_executed: None,
            native,
        });
        self.state.has_tool_calls = true;
    }

    fn open_reasoning(&mut self) -> String {
        if let Some(id) = &self.state.reasoning_id {
            return id.clone();
        }
        let id = format!("reasoning-{}", self.state.next_reasoning);
        self.state.next_reasoning += 1;
        self.state.reasoning_id = Some(id.clone());
        id
    }

    fn open_text(&mut self) -> String {
        if let Some(id) = &self.state.text_id {
            return id.clone();
        }
        let id = format!("text-{}", self.state.next_text);
        self.state.next_text += 1;
        self.state.text_id = Some(id.clone());
        id
    }

    fn end_reasoning(&mut self, out: &mut Vec<Event>) {
        let Some(id) = self.state.reasoning_id.take() else {
            return;
        };
        let signature = self.state.reasoning_signature.take();
        let native = self.signed(signature);
        self.lifecycle.reasoning_end(out, &id, native, None);
    }

    fn end_text(&mut self, out: &mut Vec<Event>) {
        let Some(id) = self.state.text_id.take() else {
            return;
        };
        let signature = self.state.text_signature.take();
        let native = self.signed(signature);
        self.lifecycle.text_end(out, &id, native, None);
    }

    fn signed(&self, signature: Option<String>) -> Option<Native> {
        signature
            .map(|signature| native(&self.metadata_key, json!({ "thoughtSignature": signature })))
    }

    /// Closes what is open and emits the finish. A stream with neither a finish reason nor usage
    /// ends without one, as the TypeScript stream does.
    fn finish(&mut self, out: &mut Vec<Event>) {
        let block_reason = match self.state.finish_reason {
            None => self
                .state
                .prompt_feedback
                .as_ref()
                .and_then(|feedback| feedback.get("blockReason"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            Some(_) => None,
        };
        let finish_reason = self.state.finish_reason.clone().or_else(|| block_reason.clone());
        if finish_reason.is_none() && self.state.usage.is_none() {
            return;
        }
        self.end_reasoning(out);
        self.end_text(out);
        let reason = if block_reason.is_some() {
            FinishReason::ContentFilter
        } else {
            map_finish_reason(finish_reason.as_deref(), self.state.has_tool_calls)
        };
        let usage = self.state.usage.as_ref().map(|usage| map_usage(usage, &self.metadata_key));
        let native = self
            .state
            .prompt_feedback
            .as_ref()
            .map(|feedback| native(&self.metadata_key, json!({ "promptFeedback": feedback })));
        self.lifecycle.finish(out, reason, finish_reason, None, usage, native);
    }
}

impl Decoder for GeminiDecoder {
    fn push(&mut self, data: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        let Frame { error, candidate, prompt_feedback, usage } = frame::parse(data, &self.route)?;
        if let Some(error) = &error {
            return Err(self.provider_error(error, data));
        }
        let finish = candidate
            .as_ref()
            .and_then(|candidate| terminal_reason(candidate.finish_reason.as_deref()))
            .map(str::to_owned);
        let failure = finish.as_deref().filter(|reason| {
            map_finish_reason(Some(reason), self.state.has_tool_calls) == FinishReason::Error
        });
        if let Some(reason) = failure {
            return Err(stopped(reason, data));
        }
        self.remember(prompt_feedback, usage, finish);
        let Some(parts) = candidate.and_then(|candidate| candidate.parts) else {
            return Ok(());
        };
        self.apply(&parts, data, out)
    }

    fn halt(&mut self, out: &mut Vec<Event>) -> Result<(), AiError> {
        self.finish(out);
        Ok(())
    }
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !text.is_empty())
}

/// The error for a response Gemini ended on a failure reason.
fn stopped(reason: &str, data: &str) -> AiError {
    let message = format!("Gemini stopped with {reason}");
    let kind =
        if is_recoverable(reason) { ErrorKind::IncompleteStream } else { ErrorKind::InvalidOutput };
    let mut error = AiError::new(kind, message);
    error.body = Some(data.to_owned());
    error.with_code(reported_code(Some(data), None))
}
