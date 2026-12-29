//! Lowers the conversation into Gemini `contents`: one turn per message, with the tool results
//! of a parallel call batch merged into one function-response turn.

use serde_json::{Map, Value, json};

use super::media;
use crate::error::AiError;
use crate::shared;
use crate::types::{
    Message, Native, Part, Request, Role, ToolCallPart, ToolContent, ToolResult, ToolResultPart,
};

const ROUTE: &str = "Gemini";
/// Google documents this sentinel for replaying function calls after their signature was lost.
const SKIP_THOUGHT_SIGNATURE_VALIDATOR: &str = "skip_thought_signature_validator";
const MEDIA_NOTE: &str = "Attached media from tool result:";

struct Turn {
    role: &'static str,
    parts: Vec<Value>,
}

impl Turn {
    fn has_function_response(&self) -> bool {
        self.parts.iter().any(|part| part.get("functionResponse").is_some())
    }
}

pub fn lower(request: &Request) -> Result<Vec<Value>, AiError> {
    let mut lowering = Lowering::new(request);
    for message in &request.messages {
        if message.role != Role::Tool {
            lowering.flush_media();
        }
        match message.role {
            Role::System => lowering.system(message)?,
            Role::User => lowering.user(message)?,
            Role::Assistant => lowering.assistant(message)?,
            Role::Tool => lowering.tool(message)?,
        }
    }
    lowering.flush_media();
    Ok(lowering.into_contents())
}

struct Lowering<'a> {
    turns: Vec<Turn>,
    /// Tool-result media held back to follow the function-response turn.
    pending_media: Vec<Value>,
    metadata_key: &'a str,
    omit_call_ids: bool,
    legacy_tool_media: bool,
}

impl<'a> Lowering<'a> {
    fn new(request: &'a Request) -> Self {
        Self {
            turns: Vec::new(),
            pending_media: Vec::new(),
            metadata_key: request.model.metadata_key(),
            omit_call_ids: omits_call_ids(&request.model.id),
            legacy_tool_media: is_legacy_media_model(&request.model.id),
        }
    }

    fn into_contents(self) -> Vec<Value> {
        self.turns
            .into_iter()
            .map(|turn| json!({ "role": turn.role, "parts": turn.parts }))
            .collect()
    }

    fn system(&mut self, message: &Message) -> Result<(), AiError> {
        let texts = message
            .content
            .iter()
            .map(|part| match part {
                Part::Text { text, .. } => Ok(text.as_str()),
                _ => Err(shared::unsupported_content(ROUTE, "system", &["text"])),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let wrapped = shared::wrap_system_update(&shared::join_text(texts));
        self.push_user_part(json!({ "text": wrapped }));
        Ok(())
    }

    /// A system update after a tool result starts its own turn, since Gemini rejects extra
    /// parts in a function-response turn.
    fn push_user_part(&mut self, part: Value) {
        match self.turns.last_mut() {
            Some(turn) if turn.role == "user" && !turn.has_function_response() => {
                turn.parts.push(part);
            }
            _ => self.turns.push(Turn { role: "user", parts: vec![part] }),
        }
    }

    fn user(&mut self, message: &Message) -> Result<(), AiError> {
        let parts = message
            .content
            .iter()
            .map(|part| match part {
                Part::Text { text, .. } => Ok(json!({ "text": text })),
                Part::Media(media) => media::lower_media(&media.media.source),
                _ => Err(shared::unsupported_content(ROUTE, "user", &["text", "media"])),
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.turns.push(Turn { role: "user", parts });
        Ok(())
    }

    fn assistant(&mut self, message: &Message) -> Result<(), AiError> {
        let mut parts = Vec::with_capacity(message.content.len());
        let mut has_signed_call = false;
        for part in &message.content {
            let lowered = match part {
                Part::Text { text, native, .. } => {
                    self.signed(json!({ "text": text }), native.as_ref())
                }
                Part::Media(media) => {
                    let value = media::lower_media(&media.media.source)?;
                    self.signed(value, media.native.as_ref())
                }
                Part::Reasoning { text, native, .. } => {
                    self.signed(json!({ "text": text, "thought": true }), native.as_ref())
                }
                Part::ToolCall(call) => self.call_part(call, &mut has_signed_call),
                _ => {
                    return Err(shared::unsupported_content(
                        ROUTE,
                        "assistant",
                        &["text", "reasoning", "tool-call", "media"],
                    ));
                }
            };
            parts.push(lowered);
        }
        self.turns.push(Turn { role: "model", parts });
        Ok(())
    }

    /// The first call of a batch without a signature gets the validator sentinel, so Gemini 3
    /// accepts a replayed call whose signature was lost. Later unsigned siblings stay unchanged.
    fn call_part(&self, call: &ToolCallPart, has_signed_call: &mut bool) -> Value {
        let signature = thought_signature(call.native.as_ref(), self.metadata_key);
        let mut function_call = Map::new();
        if !self.omit_call_ids {
            function_call.insert("id".to_owned(), json!(&call.id));
        }
        function_call.insert("name".to_owned(), json!(&call.name));
        function_call.insert("args".to_owned(), call.input.clone());
        let sent = match signature {
            Some(signature) => Some(signature.to_owned()),
            None if !*has_signed_call => Some(SKIP_THOUGHT_SIGNATURE_VALIDATOR.to_owned()),
            None => None,
        };
        if signature.is_some() {
            *has_signed_call = true;
        }
        self.with_signature(json!({ "functionCall": function_call }), sent.as_deref())
    }

    fn tool(&mut self, message: &Message) -> Result<(), AiError> {
        let mut parts = Vec::with_capacity(message.content.len());
        for part in &message.content {
            let Part::ToolResult(result) = part else {
                return Err(shared::unsupported_content(ROUTE, "tool", &["tool-result"]));
            };
            parts.push(self.function_response(result)?);
        }
        match self.turns.last_mut() {
            Some(turn) if turn.role == "user" && turn.has_function_response() => {
                turn.parts.extend(parts);
            }
            _ => self.turns.push(Turn { role: "user", parts }),
        }
        Ok(())
    }

    fn function_response(&mut self, result: &ToolResultPart) -> Result<Value, AiError> {
        let ToolResult::Content(items) = &result.result else {
            let content = shared::tool_result_text(result);
            return Ok(self.response_part(result, content, Vec::new()));
        };
        let text = items
            .iter()
            .filter_map(|item| match item {
                ToolContent::Text { text } => Some(text.as_str()),
                ToolContent::File { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut media = Vec::new();
        for item in items {
            let ToolContent::File { uri, mime, .. } = item else {
                continue;
            };
            let value = media::lower_tool_file(uri, mime)?;
            // Gemini 2.5 and nested fileData need the media in its own turn.
            if self.legacy_tool_media || value.get("fileData").is_some() {
                self.pending_media.push(value);
            } else {
                media.push(value);
            }
        }
        Ok(self.response_part(result, text, media))
    }

    fn response_part(&self, result: &ToolResultPart, content: String, media: Vec<Value>) -> Value {
        let mut response = Map::new();
        if !self.omit_call_ids {
            response.insert("id".to_owned(), json!(&result.id));
        }
        response.insert("name".to_owned(), json!(&result.name));
        response.insert("response".to_owned(), json!({ "name": result.name, "content": content }));
        if !media.is_empty() {
            response.insert("parts".to_owned(), Value::Array(media));
        }
        json!({ "functionResponse": response })
    }

    fn flush_media(&mut self) {
        if self.pending_media.is_empty() {
            return;
        }
        let mut parts = vec![json!({ "text": MEDIA_NOTE })];
        parts.append(&mut self.pending_media);
        self.turns.push(Turn { role: "user", parts });
    }

    fn signed(&self, value: Value, native: Option<&Native>) -> Value {
        self.with_signature(value, thought_signature(native, self.metadata_key))
    }

    fn with_signature(&self, mut value: Value, signature: Option<&str>) -> Value {
        if let (Some(signature), Some(object)) = (signature, value.as_object_mut()) {
            object.insert("thoughtSignature".to_owned(), json!(signature));
        }
        value
    }
}

fn thought_signature<'n>(native: Option<&'n Native>, key: &str) -> Option<&'n str> {
    native?.get(key)?.get("thoughtSignature")?.as_str()
}

/// Gemini 1.x and 2.x ignore or reject explicit function call ids; every other id gets them.
fn omits_call_ids(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("gemini") else {
        return false;
    };
    let rest = rest.strip_prefix("-live").unwrap_or(rest);
    let Some(rest) = rest.strip_prefix('-') else {
        return false;
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u64>().is_ok_and(|major| major < 3)
}

/// Gemini 2.5 rejects media nested in a function response, so its tool media is sent in a turn
/// of its own.
fn is_legacy_media_model(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    lower.match_indices("gemini-2").any(|(at, pattern)| {
        let tail = &lower.as_bytes()[at + pattern.len()..];
        matches!(tail, [b'.' | b'-', b'5']) || matches!(tail, [b'.' | b'-', b'5', b'.' | b'-', ..])
    })
}
