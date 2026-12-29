//! Orders the lowered messages: the system prefix, tool bridges, hoisted tool media and
//! mid-conversation system updates, which wait while tool calls are still unanswered.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::content::{CacheBudget, text_part};
use super::messages::{self, Lowering};
use crate::error::AiError;
use crate::shared;
use crate::types::{Message, Part, Request, Role, SystemPart};

pub struct Conversation {
    messages: Vec<Value>,
    attachments: Vec<Value>,
    pending_tools: HashSet<String>,
    system_updates: Vec<Value>,
    bridge_after_tool: bool,
}

impl Conversation {
    fn new(bridge_after_tool: bool) -> Self {
        Self {
            messages: Vec::new(),
            attachments: Vec::new(),
            pending_tools: HashSet::new(),
            system_updates: Vec::new(),
            bridge_after_tool,
        }
    }

    /// The Chat messages for a request, in the order the TypeScript lowering writes them.
    pub fn build(
        request: &Request,
        lowering: &mut Lowering<'_>,
        native_system: bool,
        bridge_after_tool: bool,
    ) -> Result<Vec<Value>, AiError> {
        let mut conversation = Self::new(bridge_after_tool);
        conversation.push_system_prefix(&request.system, &mut lowering.budget);
        for message in &request.messages {
            conversation.push_message(message, lowering, native_system)?;
        }
        conversation.flush_system_updates();
        conversation.flush_attachments();
        Ok(conversation.messages)
    }

    fn push_system_prefix(&mut self, system: &[SystemPart], budget: &mut CacheBudget) {
        if system.is_empty() {
            return;
        }
        let has_marks = system.iter().any(|p| p.cache.is_some());
        if has_marks && budget.is_enabled() {
            let parts: Vec<Value> = system
                .iter()
                .map(|p| text_part(&p.text, budget.control(p.cache.as_ref())))
                .collect();
            self.messages.push(json!({ "role": "system", "content": parts }));
        } else {
            let joined = join_texts(system.iter().map(|p| p.text.as_str()));
            self.messages.push(json!({ "role": "system", "content": joined }));
        }
    }

    fn push_message(
        &mut self,
        message: &Message,
        lowering: &mut Lowering<'_>,
        native_system: bool,
    ) -> Result<(), AiError> {
        if message.role != Role::Tool && message.role != Role::System {
            self.pending_tools.clear();
            self.flush_system_updates();
        }
        if message.role == Role::User {
            self.bridge();
        }
        match message.role {
            Role::System => self.push_system(message, lowering, native_system),
            Role::Tool => self.push_tool(message, lowering),
            Role::Assistant if is_empty_turn(message) => Ok(()),
            Role::User | Role::Assistant => self.push_turn(message, lowering),
        }
    }

    fn push_turn(&mut self, message: &Message, lowering: &mut Lowering<'_>) -> Result<(), AiError> {
        self.flush_attachments();
        if message.role == Role::Assistant {
            for part in &message.content {
                if let Part::ToolCall(call) = part {
                    self.pending_tools.insert(call.id.clone());
                }
            }
        }
        let lowered = if message.role == Role::User {
            messages::lower_user(lowering, &message.content)?
        } else {
            messages::lower_assistant(lowering, &message.content)?
        };
        self.push_user_merged(lowered);
        Ok(())
    }

    fn push_tool(&mut self, message: &Message, lowering: &mut Lowering<'_>) -> Result<(), AiError> {
        let results: Vec<&crate::types::ToolResultPart> = message
            .content
            .iter()
            .filter_map(|p| match p {
                Part::ToolResult(result) => Some(result),
                _ => None,
            })
            .collect();
        let (tool_messages, attachments) = messages::lower_tool_results(lowering, &results)?;
        self.messages.extend(tool_messages);
        self.attachments.extend(attachments);
        for result in &results {
            self.pending_tools.remove(&result.id);
        }
        if self.pending_tools.is_empty() {
            self.flush_system_updates();
        }
        Ok(())
    }

    fn push_system(
        &mut self,
        message: &Message,
        lowering: &mut Lowering<'_>,
        native_system: bool,
    ) -> Result<(), AiError> {
        let texts = system_texts(lowering.route, message)?;
        if native_system {
            let lowered = system_update_value(&texts, &mut lowering.budget);
            if self.pending_tools.is_empty() {
                self.flush_attachments();
                self.bridge();
                self.messages.push(lowered);
            } else {
                self.system_updates.push(lowered);
            }
            return Ok(());
        }
        let joined = shared::join_text(texts.iter().map(SystemText::text));
        let cache = texts.last().and_then(|t| t.cache.as_ref());
        let wrapped = shared::wrap_system_update(&joined);
        let control = lowering.budget.control(cache);
        self.bridge();
        self.push_wrapped(wrapped, control);
        Ok(())
    }

    /// A wrapped update goes after any hoisted attachments, merged into a preceding user text.
    fn push_wrapped(&mut self, text: String, control: Option<Value>) {
        if !self.attachments.is_empty() {
            let mut content: Vec<Value> = std::mem::take(&mut self.attachments);
            content.push(text_part(&text, control));
            self.messages.push(json!({ "role": "user", "content": content }));
            return;
        }
        let previous = self.messages.last_mut();
        match previous {
            Some(previous) if previous.get("role") == Some(&json!("user")) => {
                append_user_text(previous, &text, control);
            }
            _ => {
                let content = match control {
                    Some(control) => json!([text_part(&text, Some(control))]),
                    None => json!(text),
                };
                self.messages.push(json!({ "role": "user", "content": content }));
            }
        }
    }

    fn push_user_merged(&mut self, next: Value) {
        if !self.bridge_after_tool {
            self.messages.push(next);
            return;
        }
        let Some(previous) = self.messages.last().cloned() else {
            self.messages.push(next);
            return;
        };
        if previous.get("role") != Some(&json!("user")) || next.get("role") != Some(&json!("user"))
        {
            self.messages.push(next);
            return;
        }
        let merged = match (
            previous.get("content").and_then(Value::as_str),
            next.get("content").and_then(Value::as_str),
        ) {
            (Some(a), Some(b)) => json!(format!("{a}\n{b}")),
            _ => {
                let mut parts = user_parts(&previous);
                parts.extend(user_parts(&next));
                json!(parts)
            }
        };
        let last = self.messages.len() - 1;
        self.messages[last] = json!({ "role": "user", "content": merged });
    }

    fn bridge(&mut self) {
        if self.bridge_after_tool
            && self.messages.last().and_then(|m| m.get("role")) == Some(&json!("tool"))
        {
            self.messages.push(json!({ "role": "assistant", "content": "Done." }));
        }
    }

    fn flush_attachments(&mut self) {
        if self.attachments.is_empty() {
            return;
        }
        self.bridge();
        let content = std::mem::take(&mut self.attachments);
        self.messages.push(json!({ "role": "user", "content": content }));
    }

    fn flush_system_updates(&mut self) {
        if self.system_updates.is_empty() {
            return;
        }
        self.flush_attachments();
        self.bridge();
        let updates = std::mem::take(&mut self.system_updates);
        self.messages.extend(updates);
    }
}

/// A system update that stays a system message: a text array when marked, else joined text.
fn system_update_value(texts: &[SystemText], budget: &mut CacheBudget) -> Value {
    if texts.iter().any(|t| t.cache.is_some()) && budget.is_enabled() {
        let parts: Vec<Value> =
            texts.iter().map(|t| text_part(&t.text, budget.control(t.cache.as_ref()))).collect();
        return json!({ "role": "system", "content": parts });
    }
    json!({ "role": "system", "content": join_texts(texts.iter().map(|t| t.text.as_str())) })
}

fn append_user_text(previous: &mut Value, text: &str, control: Option<Value>) {
    match (previous.get("content").cloned(), control) {
        (Some(Value::String(prior)), None) => {
            previous["content"] = json!(format!("{prior}\n{text}"));
        }
        (Some(Value::String(prior)), Some(control)) => {
            previous["content"] = json!([text_part(&prior, None), text_part(text, Some(control))]);
        }
        (Some(Value::Array(mut parts)), control) => {
            parts.push(text_part(text, control));
            previous["content"] = Value::Array(parts);
        }
        _ => {}
    }
}

fn user_parts(message: &Value) -> Vec<Value> {
    match message.get("content") {
        Some(Value::String(text)) => vec![text_part(text, None)],
        Some(Value::Array(parts)) => parts.clone(),
        _ => Vec::new(),
    }
}

fn is_empty_turn(message: &Message) -> bool {
    message.content.iter().all(|part| match part {
        Part::Reasoning { .. } => true,
        Part::Text { text, .. } => text.trim().is_empty(),
        _ => false,
    })
}

struct SystemText {
    text: String,
    cache: Option<crate::types::CacheHint>,
}

impl SystemText {
    fn text(&self) -> &str {
        &self.text
    }
}

/// Text-only system content; a system message with other content is refused.
fn system_texts(route: &str, message: &Message) -> Result<Vec<SystemText>, AiError> {
    message
        .content
        .iter()
        .map(|part| match part {
            Part::Text { text, cache, .. } => {
                Ok(SystemText { text: text.clone(), cache: cache.clone() })
            }
            _ => Err(shared::unsupported_content(route, "system", &["text"])),
        })
        .collect()
}

fn join_texts<'a>(texts: impl Iterator<Item = &'a str>) -> String {
    shared::join_text(texts)
}
