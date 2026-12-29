//! Lowers the conversation into Responses input items: messages, reasoning, calls, outputs
//! and media. Items are built as JSON values in the order the wire expects.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::Flavor;
use super::hosted;
use super::openai::{self, ChangeLowering};
use crate::error::AiError;
use crate::protocols::freeform::{self, Custom};
use crate::shared::{data_url, join_text, tool_result_text, unsupported_content};
use crate::types::{
    Media, MediaPart, MediaSource, Message, Native, Part, Request, Role, ToolCallPart, ToolContent,
    ToolResult, ToolResultPart,
};

/// The reasoning effort a turn started with, when the request carries no effort of its own.
pub const DEFAULT_EFFORT: &str = "medium";

/// The phase a message or text part is in: `null`, `commentary` or `final_answer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Null,
    Commentary,
    FinalAnswer,
}

impl Phase {
    /// The phase a provider value names; anything else is no phase.
    pub fn parse(value: &Value) -> Option<Self> {
        match value {
            Value::Null => Some(Self::Null),
            Value::String(text) if text == "commentary" => Some(Self::Commentary),
            Value::String(text) if text == "final_answer" => Some(Self::FinalAnswer),
            _ => None,
        }
    }

    pub fn json(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Commentary => json!("commentary"),
            Self::FinalAnswer => json!("final_answer"),
        }
    }
}

/// Everything the lowering reads from the request, fixed before the first message.
pub struct Ctx<'a> {
    pub request: &'a Request,
    pub flavor: Flavor,
    /// The provider data key this route files its fields under.
    pub key: &'a str,
    pub custom: &'a HashMap<String, Custom>,
    /// Calls may stay open across turns: the route and the model both take async tools.
    pub async_tools: bool,
    /// Calls whose final result is still to come.
    pub running: HashSet<&'a str>,
    /// Whether effort markers survive: the body then sends them as configuration updates.
    pub keep_effort: bool,
}

/// Lowers every message, in order.
pub fn lower_messages(
    ctx: &Ctx<'_>,
    changes: &mut Option<ChangeLowering>,
) -> Result<Vec<Value>, AiError> {
    let mut input = Vec::new();
    for message in &ctx.request.messages {
        match message.role {
            Role::System => system_message(ctx, message, changes, &mut input)?,
            Role::User => user_message(ctx, message, &mut input)?,
            Role::Assistant => assistant_message(ctx, message, &mut input)?,
            Role::Tool => tool_message(ctx, message, &mut input)?,
        }
    }
    Ok(input)
}

fn system_message(
    ctx: &Ctx<'_>,
    message: &Message,
    changes: &mut Option<ChangeLowering>,
    input: &mut Vec<Value>,
) -> Result<(), AiError> {
    if let Some(effort) = effort_part(message) {
        if !ctx.keep_effort {
            return Ok(());
        }
        let level = effort.0.clone().unwrap_or_else(|| DEFAULT_EFFORT.to_owned());
        if input.last().is_some_and(|item| item["type"] == "configuration_update") {
            input.pop();
        }
        input.push(json!({ "type": "configuration_update", "reasoning": { "effort": level } }));
        return Ok(());
    }
    if let (Some(tool_changes), Some(lowering)) = (&message.tools, changes.as_mut()) {
        input.extend(lowering.lower(tool_changes, ctx.custom)?);
        if message.content.is_empty() {
            return Ok(());
        }
    }
    let text = system_text(ctx.flavor, message)?;
    input.push(json!({ "type": "message", "role": "developer", "content": text }));
    Ok(())
}

/// The text of a mid-conversation system message, which must be text only.
fn system_text(flavor: Flavor, message: &Message) -> Result<String, AiError> {
    let mut texts = Vec::with_capacity(message.content.len());
    for part in &message.content {
        match part {
            Part::Text { text, .. } => texts.push(text.as_str()),
            other => {
                return Err(unsupported_content(flavor.name(), "system", &[other.kind()]));
            }
        }
    }
    Ok(join_text(texts))
}

/// The effort a single-part system message carries, if it is an effort marker.
fn effort_part(message: &Message) -> Option<(Option<String>, Option<String>)> {
    match message.content.as_slice() {
        [Part::Effort { effort, previous }] if message.role == Role::System => {
            Some((effort.clone(), previous.clone()))
        }
        _ => None,
    }
}

/// Provider metadata on a user or assistant message.
pub struct MessageMeta {
    pub item_id: Option<String>,
    pub status: Option<String>,
    pub phase: Option<Phase>,
}

/// Reads a message's provider fields; a field of the wrong type fails the request.
pub fn message_meta(
    native: Option<&Native>,
    key: &str,
    flavor: Flavor,
) -> Result<MessageMeta, AiError> {
    let Some(fields) = native.and_then(|n| n.get(key)) else {
        return Ok(MessageMeta { item_id: None, status: None, phase: None });
    };
    let malformed =
        || AiError::invalid_request(format!("{} message metadata is malformed", flavor.name()));
    let text = |name: &str| -> Result<Option<String>, AiError> {
        match fields.get(name) {
            None => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.clone())),
            Some(_) => Err(malformed()),
        }
    };
    let phase = match fields.get("phase") {
        None => None,
        Some(value) => Some(Phase::parse(value).ok_or_else(malformed)?),
    };
    Ok(MessageMeta { item_id: text("itemId")?, status: text("status")?, phase })
}

fn user_message(ctx: &Ctx<'_>, message: &Message, input: &mut Vec<Value>) -> Result<(), AiError> {
    let meta = message_meta(message.native.as_ref(), ctx.key, ctx.flavor)?;
    let mut content = Vec::with_capacity(message.content.len());
    for part in &message.content {
        content.push(match part {
            Part::Text { text, .. } => json!({ "type": "input_text", "text": text }),
            Part::Media(media) => lower_media(ctx, media)?,
            other => return Err(unsupported_content(ctx.flavor.name(), "user", &[other.kind()])),
        });
    }
    if content.is_empty() {
        return Ok(());
    }
    let mut item = json!({ "type": "message", "role": "user", "content": content });
    set_opt(&mut item, "id", meta.item_id.as_deref());
    set_opt(&mut item, "status", meta.status.as_deref());
    input.push(item);
    Ok(())
}

fn set_opt(item: &mut Value, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        item[key] = json!(value);
    }
}

/// The item id a provider gave an output item. Server ids need a nonempty prefix and suffix.
pub fn item_id(native: Option<&Native>, key: &str) -> Option<String> {
    let id = native?.get(key)?.get("itemId")?.as_str()?;
    let separator = id.find('_')?;
    (separator > 0 && separator < id.len() - 1).then(|| id.to_owned())
}

/// The assistant turn's text, grouped by item and phase, flushed before each other part kind.
struct TextRun<'a> {
    parts: Vec<&'a str>,
    /// Each text part's own item id and phase, which may differ from the message's.
    slots: Vec<(Option<String>, Option<Phase>)>,
}

fn assistant_message(
    ctx: &Ctx<'_>,
    message: &Message,
    input: &mut Vec<Value>,
) -> Result<(), AiError> {
    let meta = message_meta(message.native.as_ref(), ctx.key, ctx.flavor)?;
    let mut run = TextRun { parts: Vec::new(), slots: Vec::new() };
    let mut reasoning_at: HashMap<String, usize> = HashMap::new();
    let mut hosted_done: HashSet<String> = HashSet::new();
    let mut called_tool = false;
    let rejects_commentary = served_by_meta(ctx.request);
    for part in &message.content {
        match part {
            Part::Compaction { provider, id, encrypted, .. } => {
                flush_text(&meta, &mut run, called_tool, rejects_commentary, input);
                let Some(encrypted) =
                    encrypted.as_ref().filter(|_| *provider == ctx.request.model.provider)
                else {
                    return Err(AiError::invalid_request(
                        "Compaction state must be replayed to its originating provider and API",
                    ));
                };
                let mut item = json!({ "type": "compaction", "encrypted_content": encrypted });
                set_opt(&mut item, "id", id.as_deref());
                input.push(item);
            }
            Part::Text { text, native, .. } => {
                let id = item_id(native.as_ref(), ctx.key).or_else(|| meta.item_id.clone());
                let phase = native
                    .as_ref()
                    .and_then(|n| n.get(ctx.key))
                    .and_then(|m| m.get("phase"))
                    .and_then(Phase::parse);
                run.parts.push(text);
                run.slots.push((id, phase));
            }
            Part::Reasoning { .. } => {
                flush_text(&meta, &mut run, called_tool, rejects_commentary, input);
                push_reasoning(ctx, part, &mut reasoning_at, input);
            }
            Part::ToolCall(call) => {
                flush_text(&meta, &mut run, called_tool, rejects_commentary, input);
                if call.provider_executed == Some(true) {
                    continue;
                }
                let custom = custom_for(ctx, call.namespace.as_deref(), &call.name);
                let is_async = ctx.async_tools
                    && (call
                        .native
                        .as_ref()
                        .and_then(|n| n.get(ctx.key))
                        .and_then(|m| m.get("async"))
                        == Some(&Value::Bool(true))
                        || ctx.running.contains(call.id.as_str()));
                input.push(lower_tool_call(call, ctx.key, custom, is_async));
                called_tool = true;
            }
            Part::ToolResult(result) if result.provider_executed == Some(true) => {
                flush_text(&meta, &mut run, called_tool, rejects_commentary, input);
                lower_hosted_result(ctx, result, &mut hosted_done, input)?;
            }
            Part::Media(media) => {
                flush_text(&meta, &mut run, called_tool, rejects_commentary, input);
                let content = vec![lower_media(ctx, media)?];
                input.push(json!({ "type": "message", "role": "user", "content": content }));
            }
            _ => {
                return Err(unsupported_content(
                    ctx.flavor.name(),
                    "assistant",
                    &["text", "reasoning", "tool-call", "tool-result", "media"],
                ));
            }
        }
    }
    flush_text(&meta, &mut run, called_tool, rejects_commentary, input);
    Ok(())
}

/// Emits the pending assistant text as message items, one per run of equal item and phase.
fn flush_text(
    meta: &MessageMeta,
    run: &mut TextRun<'_>,
    called_tool: bool,
    rejects_commentary: bool,
    input: &mut Vec<Value>,
) {
    let mut groups: Vec<(Option<String>, Option<Phase>, Vec<&str>)> = Vec::new();
    for (text, (id, declared)) in run.parts.iter().zip(run.slots.iter()) {
        let id = id.clone().or_else(|| meta.item_id.clone());
        let declared = declared.or(meta.phase);
        let phase = match declared {
            Some(Phase::Commentary) if called_tool && rejects_commentary => None,
            other => other,
        };
        match groups.last_mut() {
            Some(group) if group.0 == id && group.1 == phase => group.2.push(text),
            _ => groups.push((id, phase, vec![text])),
        }
    }
    for (id, phase, texts) in groups {
        let content: Vec<Value> =
            texts.into_iter().map(|text| json!({ "type": "output_text", "text": text })).collect();
        let mut item = json!({ "type": "message", "role": "assistant", "status": "completed", "content": content });
        set_opt(&mut item, "id", id.as_deref());
        if let Some(phase) = phase {
            item["phase"] = phase.json();
        }
        input.push(item);
    }
    run.parts.clear();
    run.slots.clear();
}

/// A reasoning part as a reasoning item. Parts that share an item id merge into one item.
fn push_reasoning(
    ctx: &Ctx<'_>,
    part: &Part,
    reasoning_at: &mut HashMap<String, usize>,
    input: &mut Vec<Value>,
) {
    let Part::Reasoning { text, native, .. } = part else {
        return;
    };
    let Some(fields) = native.as_ref().and_then(|n| n.get(ctx.key)) else {
        return;
    };
    let id = item_id(native.as_ref(), ctx.key);
    let encrypted_content = match fields.get("reasoningEncryptedContent") {
        Some(Value::String(value)) => Some(Value::String(value.clone())),
        Some(Value::Null) => Some(Value::Null),
        _ => None,
    };
    let carried = matches!(&encrypted_content, Some(Value::String(content)) if !content.is_empty());
    if text.is_empty() && !carried {
        return;
    }
    let summary: Vec<Value> = if text.is_empty() {
        Vec::new()
    } else {
        vec![json!({ "type": "summary_text", "text": text })]
    };
    if let Some(&at) = id.as_ref().and_then(|id| reasoning_at.get(id)) {
        if let Some(item) = input.get_mut(at).and_then(Value::as_object_mut) {
            if let Some(Value::Array(existing)) = item.get_mut("summary") {
                existing.extend(summary);
            }
            if let Some(Value::String(content)) = &encrypted_content {
                item.insert("encrypted_content".to_owned(), json!(content));
            }
        }
        return;
    }
    let mut item = Map::new();
    item.insert("type".to_owned(), json!("reasoning"));
    if let Some(id) = &id {
        item.insert("id".to_owned(), json!(id));
    }
    item.insert("summary".to_owned(), Value::Array(summary));
    if let Some(content) = encrypted_content {
        item.insert("encrypted_content".to_owned(), content);
    }
    if let Some(id) = id {
        reasoning_at.insert(id, input.len());
    }
    input.push(Value::Object(item));
}

fn custom_for<'a>(ctx: &'a Ctx<'_>, namespace: Option<&str>, name: &str) -> Option<&'a Custom> {
    if namespace.is_some() {
        return None;
    }
    ctx.custom.get(name)
}

/// A call replays as the type its tool is declared with now; its item id survives only while that type holds.
fn lower_tool_call(
    call: &ToolCallPart,
    key: &str,
    custom: Option<&Custom>,
    is_async: bool,
) -> Value {
    let id = freeform::keeps_item_id(call.native.as_ref(), key, custom.is_some())
        .then(|| item_id(call.native.as_ref(), key))
        .flatten();
    let mut item = match custom {
        Some(custom) => {
            let header = call
                .native
                .as_ref()
                .and_then(|n| n.get(key))
                .and_then(|m| m.get("header"))
                .and_then(Value::as_str);
            let raw = freeform::to_raw(custom, &call.input, header);
            json!({ "type": "custom_tool_call", "call_id": call.id, "name": call.name, "input": raw, "status": "completed" })
        }
        None => {
            let mut item = json!({
                "type": "function_call",
                "call_id": call.id,
                "name": call.name,
                "arguments": serde_json::to_string(&call.input).unwrap_or_default(),
                // Responses returns calls as completed; replaying them the same way keeps continuation prefixes matching.
                "status": "completed",
            });
            set_opt(&mut item, "namespace", call.namespace.as_deref());
            item
        }
    };
    set_opt(&mut item, "id", id.as_deref());
    if is_async {
        item["async"] = json!(true);
    }
    item
}

/// A hosted tool's result that the provider kept whole replays as that item, once.
fn lower_hosted_result(
    ctx: &Ctx<'_>,
    result: &ToolResultPart,
    done: &mut HashSet<String>,
    input: &mut Vec<Value>,
) -> Result<(), AiError> {
    let id = item_id(result.native.as_ref(), ctx.key);
    let replay = match &result.result {
        ToolResult::Json(value) if hosted::is_replayable(value, ctx.flavor) => Some(value),
        _ => None,
    };
    if let (Some(id), Some(value)) = (&id, replay)
        && value.get("id").and_then(Value::as_str) == Some(id.as_str())
    {
        if done.insert(id.clone()) {
            input.push(value.clone());
        }
        return Ok(());
    }
    let content = match &result.result {
        ToolResult::Content(items) => items
            .iter()
            .map(|item| lower_tool_file_item(ctx, item))
            .collect::<Result<Vec<_>, _>>()?,
        _ => vec![json!({ "type": "input_text", "text": tool_result_text(result) })],
    };
    input.push(json!({ "type": "message", "role": "user", "content": content }));
    Ok(())
}

fn tool_message(ctx: &Ctx<'_>, message: &Message, input: &mut Vec<Value>) -> Result<(), AiError> {
    for part in &message.content {
        let Part::ToolResult(result) = part else {
            return Err(unsupported_content(ctx.flavor.name(), "tool", &[part.kind()]));
        };
        // An async call's running result has no output: the call stays unanswered until its final result.
        if result.running == Some(true) {
            continue;
        }
        let custom = custom_for(ctx, result.namespace.as_deref(), &result.name).is_some();
        input.push(json!({
            "type": if custom { "custom_tool_call_output" } else { "function_call_output" },
            "call_id": result.id,
            "output": tool_output(ctx, result)?,
        }));
    }
    Ok(())
}

fn tool_output(ctx: &Ctx<'_>, result: &ToolResultPart) -> Result<Value, AiError> {
    match &result.result {
        ToolResult::Content(items) => Ok(Value::Array(
            items
                .iter()
                .map(|item| lower_tool_file_item(ctx, item))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        _ => Ok(Value::String(tool_result_text(result))),
    }
}

fn lower_tool_file_item(ctx: &Ctx<'_>, item: &ToolContent) -> Result<Value, AiError> {
    match item {
        ToolContent::Text { text } => Ok(json!({ "type": "input_text", "text": text })),
        ToolContent::File { uri, mime, name } => {
            let media = MediaPart {
                media: Media { source: tool_file_source(uri, mime) },
                filename: name.clone(),
                ..MediaPart::default()
            };
            lower_media(ctx, &media)
        }
    }
}

/// A tool file's source: a data URL's payload, a remote URL, or bare base64, under the declared MIME type.
fn tool_file_source(uri: &str, mime: &str) -> MediaSource {
    let media_type = mime.to_ascii_lowercase();
    if let Some(payload) = data_url_payload(uri) {
        return MediaSource::Base64 { data: payload.to_owned(), media_type };
    }
    if uri.contains("://") {
        return MediaSource::Url { url: uri.to_owned(), media_type: Some(media_type) };
    }
    MediaSource::Base64 { data: uri.to_owned(), media_type }
}

/// The base64 payload of a `data:<type>;base64,` URL.
fn data_url_payload(uri: &str) -> Option<&str> {
    let rest = uri.strip_prefix("data:")?;
    let comma = rest.find(',')?;
    rest[..comma].to_ascii_lowercase().ends_with(";base64").then(|| &rest[comma + 1..])
}

/// The data URL of inline media; remote and referenced media have none.
pub fn inline_url(media: &Media) -> Option<String> {
    match &media.source {
        MediaSource::Bytes { data, media_type } | MediaSource::Base64 { data, media_type } => {
            Some(data_url(&media_type.to_ascii_lowercase(), data))
        }
        MediaSource::Url { .. } | MediaSource::Ref { .. } => None,
    }
}

/// The kind of media a media type names: image, video, audio, document or other.
pub fn media_kind(lower: &str) -> &'static str {
    if lower.starts_with("image/") {
        "image"
    } else if lower.starts_with("video/") {
        "video"
    } else if lower.starts_with("audio/") {
        "audio"
    } else if lower == "application/pdf" || lower.starts_with("text/") {
        "document"
    } else {
        "other"
    }
}

fn inline_required(route: &str, source: &str) -> AiError {
    AiError::invalid_request(format!(
        "{route} requires inline media (bytes or base64); {source} sources must be materialized first"
    ))
}

/// The media part as a Responses content item: an image, a file, or a video or audio item.
pub fn lower_media(ctx: &Ctx<'_>, part: &MediaPart) -> Result<Value, AiError> {
    if let Some(value) = openai::media_override(ctx.flavor, part, ctx.request) {
        return Ok(value);
    }
    let fields = part.native.as_ref().and_then(|n| n.get(ctx.key));
    let detail = match fields.and_then(|f| f.get("detail")) {
        None => None,
        Some(Value::String(detail)) => Some(detail.clone()),
        Some(_) => return Err(AiError::invalid_request("image detail must be a string")),
    };
    let mime = part.media.media_type().unwrap_or_default().to_ascii_lowercase();
    let url = match &part.media.source {
        MediaSource::Url { url, .. } => Some(url.clone()),
        _ => None,
    };
    let location = match &url {
        Some(url) => url.clone(),
        None => inline_location(ctx, &part.media)?,
    };
    let kind = media_kind(&mime);
    if kind != "image" {
        if kind == "video" {
            return Ok(json!({ "type": "input_video", "video_url": location }));
        }
        let mut item = json!({ "type": "input_file" });
        if let Some(url) = url {
            item["file_url"] = json!(url);
        } else {
            let filename = part.filename.clone().unwrap_or_else(|| {
                if mime == "application/pdf" {
                    "document.pdf".to_owned()
                } else {
                    "file".to_owned()
                }
            });
            item["filename"] = json!(filename);
            item["file_data"] = json!(location);
        }
        set_opt(&mut item, "detail", detail.as_deref());
        return Ok(item);
    }
    Ok(json!({
        "type": "input_image",
        "image_url": location,
        "detail": detail.unwrap_or_else(|| "auto".to_owned()),
    }))
}

fn inline_location(ctx: &Ctx<'_>, media: &Media) -> Result<String, AiError> {
    match inline_url(media) {
        Some(url) => Ok(url),
        None => Err(inline_required(ctx.flavor.name(), source_name(media))),
    }
}

fn source_name(media: &Media) -> &'static str {
    match media.source {
        MediaSource::Ref { .. } => "reference",
        _ => "url",
    }
}

/// Whether the request's model is served by Meta's Responses, which this route shares quirks with.
pub fn served_by_meta(request: &Request) -> bool {
    let id = request.model.id.to_ascii_lowercase();
    request.model.provider == "meta" || id.starts_with("muse-") || id.contains("/muse-")
}

/// Moves a tool output's audio and video to a user message after the whole result batch, as
/// Meta's Responses requires; the output keeps its text.
pub fn attach_tool_media(items: Vec<Value>) -> Vec<Value> {
    let mut input = Vec::with_capacity(items.len());
    let mut media: Vec<Value> = Vec::new();
    let flush = |input: &mut Vec<Value>, media: &mut Vec<Value>| {
        if !media.is_empty() {
            input.push(
                json!({ "type": "message", "role": "user", "content": std::mem::take(media) }),
            );
        }
    };
    for item in items {
        if !is_tool_output(&item) {
            flush(&mut input, &mut media);
            input.push(item);
            continue;
        }
        let Some(parts) = item["output"].as_array().cloned() else {
            input.push(item);
            continue;
        };
        let (moved, kept): (Vec<Value>, Vec<Value>) = parts.into_iter().partition(is_moved_media);
        let output = if kept.is_empty() && !moved.is_empty() {
            Value::String(attachment_notice(&moved))
        } else {
            Value::Array(kept)
        };
        media.extend(moved);
        let mut replaced = item.clone();
        replaced["output"] = output;
        input.push(replaced);
    }
    flush(&mut input, &mut media);
    input
}

fn attachment_notice(moved: &[Value]) -> String {
    let videos = moved.iter().filter(|p| p["type"] == "input_video").count();
    let label = if videos == moved.len() {
        "Video"
    } else if videos > 0 {
        "Media"
    } else {
        "Audio"
    };
    format!("{label} attached in the following user message.")
}

fn is_tool_output(item: &Value) -> bool {
    matches!(item["type"].as_str(), Some("function_call_output" | "custom_tool_call_output"))
}

fn is_moved_media(part: &Value) -> bool {
    match part["type"].as_str() {
        Some("input_video" | "input_audio") => true,
        Some("input_file") => part["file_data"]
            .as_str()
            .is_some_and(|data| data.to_ascii_lowercase().starts_with("data:audio/")),
        _ => false,
    }
}

/// The developer message that leads the input, followed by the messages.
pub fn lower_conversation(
    ctx: &Ctx<'_>,
    changes: &mut Option<ChangeLowering>,
) -> Result<Vec<Value>, AiError> {
    let system: Vec<&str> = ctx.request.system.iter().map(|part| part.text.as_str()).collect();
    let system = join_text(system);
    let messages = lower_messages(ctx, changes)?;
    let mut input = Vec::with_capacity(messages.len() + 1);
    if !system.is_empty() {
        input.push(json!({ "type": "message", "role": "developer", "content": system }));
    }
    if served_by_meta(ctx.request) {
        input.extend(attach_tool_media(messages));
    } else {
        input.extend(messages);
    }
    Ok(input)
}
