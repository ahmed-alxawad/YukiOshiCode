//! What OpenAI's Responses adds to the baseline: in-place tool changes through
//! `additional_tools`, native tools, persistent reasoning and effort updates.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::input::{inline_url, media_kind};
use super::tools::{lower_custom, lower_function};
use crate::error::AiError;
use crate::prepare::flatten_tools;
use crate::protocols::freeform::Custom;
use crate::types::{
    Capabilities, MediaPart, MediaSource, Request, ToolChanges, ToolChoice, ToolDefinition,
    ToolEntry, ToolUpdate,
};

const NAME: &str = "OpenAI Responses";

/// Native option keys the OpenAI body reads, on top of the baseline's.
pub const NATIVE_KEYS: [&str; 18] = [
    "store",
    "metadata",
    "safetyIdentifier",
    "streamOptions",
    "topLogprobs",
    "reasoningEffort",
    "reasoningSummary",
    "include",
    "textVerbosity",
    "serviceTier",
    "truncation",
    "allowedTools",
    "maxToolCalls",
    "parallelToolCalls",
    "reasoningMode",
    "reasoningContext",
    "contextManagement",
    "experimental",
];

/// The effort a model takes as per-turn updates: GPT-6 and later, unless the request pins
/// a context management or pro mode, or uses persistent reasoning.
pub fn supports_effort_updates(request: &Request) -> bool {
    if request.native.as_ref().is_some_and(|n| n.contains_key("contextManagement")) {
        return false;
    }
    if persistent_requested(request) {
        return false;
    }
    if request.native.as_ref().and_then(|n| n.get("reasoningMode")) == Some(&json!("pro")) {
        return false;
    }
    let pro_body = request
        .http
        .as_ref()
        .and_then(|h| h.body.as_ref())
        .and_then(|b| b.get("reasoning"))
        .and_then(|r| r.get("mode"))
        == Some(&json!("pro"));
    if pro_body {
        return false;
    }
    let override_value = reasoning_updates(request.model.capabilities.as_ref());
    if let Some(value) = override_value {
        return value;
    }
    gpt_major(&request.model.id).is_some_and(|major| major >= 6)
}

fn reasoning_updates(capabilities: Option<&Capabilities>) -> Option<bool> {
    capabilities.and_then(|c| c.reasoning.as_ref()).and_then(|r| r.updates)
}

/// The major version of a `gpt-N` model id, as the pattern `(?:^|/)gpt-(\d+)(?:\.\d+)?(?:-|$)` reads it.
fn gpt_major(id: &str) -> Option<u64> {
    let lower = id.to_ascii_lowercase();
    let mut starts = vec![0];
    starts.extend(lower.match_indices('/').map(|(at, _)| at + 1));
    starts.into_iter().find_map(|start| {
        let rest = lower[start..].strip_prefix("gpt-")?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }
        let after = &rest[digits.len()..];
        let after = match after.strip_prefix('.') {
            Some(tail) => {
                let fraction = tail.chars().take_while(char::is_ascii_digit).count();
                if fraction == 0 { after } else { &tail[fraction..] }
            }
            None => after,
        };
        (after.is_empty() || after.starts_with('-')).then(|| digits.parse().ok()).flatten()
    })
}

/// Whether tool changes can be sent in place: the model takes `add` and the request keeps context management off.
pub fn declares_in_place(request: &Request) -> bool {
    let no_management =
        !request.native.as_ref().is_some_and(|n| n.contains_key("contextManagement"));
    no_management && tool_updates(request).contains(&ToolUpdate::Add)
}

fn tool_updates(request: &Request) -> Vec<ToolUpdate> {
    request
        .model
        .capabilities
        .as_ref()
        .and_then(|c| c.tools.as_ref())
        .and_then(|t| t.updates.clone())
        .unwrap_or_default()
}

/// Whether the request asks for persistent reasoning, whatever its deadline.
pub fn persistent_requested(request: &Request) -> bool {
    request
        .native
        .as_ref()
        .and_then(|n| n.get("experimental"))
        .is_some_and(|e| e.get("persistentReasoning").is_some())
}

/// The OpenAI media forms the baseline does not have: a video file reference and inline audio.
pub fn media_override(flavor: super::Flavor, part: &MediaPart, request: &Request) -> Option<Value> {
    if flavor != super::Flavor::OpenAi {
        return None;
    }
    let kind = part.media.media_type().map(|t| media_kind(&t.to_ascii_lowercase()));
    if kind == Some("video")
        && let MediaSource::Ref { id, provider, .. } = &part.media.source
        && *provider == request.model.provider
    {
        return Some(
            json!({ "type": "input_video_reference", "execution": "server", "file_id": id }),
        );
    }
    if kind != Some("audio") {
        return None;
    }
    let audio_url = inline_url(&part.media)?;
    let media_type = part.media.media_type().unwrap_or_default().to_ascii_lowercase();
    if media_type != "audio/pcm" {
        return Some(json!({ "type": "input_audio", "audio_url": audio_url }));
    }
    Some(json!({
        "type": "input_audio",
        "audio_url": audio_url,
        "format": { "type": "audio/pcm" },
    }))
}

/// The item types that carry persistent reasoning's timing; they replay only while it is on.
pub fn is_persistent_item(item: &Value) -> bool {
    matches!(
        item["type"].as_str(),
        Some("reasoning_deadline" | "current_time_reminder" | "clock_call" | "clock_call_output")
    )
}

/// Lowers one request's tool changes, in message order. Each `additional_tools` item after the
/// first carries a hint that it adds to the tools declared before it, and names the tools
/// removed and not declared again since.
pub struct ChangeLowering {
    declared: bool,
    unavailable: Vec<String>,
}

impl ChangeLowering {
    pub fn new(declared_in_place: bool) -> Self {
        Self { declared: declared_in_place, unavailable: Vec::new() }
    }

    pub fn lower(
        &mut self,
        changes: &ToolChanges,
        custom: &HashMap<String, Custom>,
    ) -> Result<Vec<Value>, AiError> {
        for entry in &changes.add {
            self.unavailable.retain(|name| name != entry.name());
        }
        let mut out = Vec::new();
        if self.declared && !changes.add.is_empty() {
            out.push(developer(&incremental_notice(&self.unavailable)));
        }
        if !changes.add.is_empty() {
            let tools = changes
                .add
                .iter()
                .map(|entry| lower_entry(entry, custom))
                .collect::<Result<Vec<_>, _>>()?;
            out.push(json!({ "type": "additional_tools", "role": "developer", "tools": tools }));
        }
        self.declared = self.declared || !changes.add.is_empty();
        for name in &changes.remove {
            if !self.unavailable.contains(name) {
                self.unavailable.push(name.clone());
            }
        }
        if !changes.remove.is_empty() {
            out.push(developer(&removal_notice(&changes.remove)));
        }
        Ok(out)
    }
}

fn developer(content: &str) -> Value {
    json!({ "type": "message", "role": "developer", "content": content })
}

fn incremental_notice(unavailable: &[String]) -> String {
    let mut lines = vec![
        "Tool update: the tools below are added to the ones you already have. Earlier tools stay available unless marked unavailable, and a tool declared again replaces its earlier definition.".to_owned(),
    ];
    if !unavailable.is_empty() {
        lines.push(format!("Still unavailable: {}.", unavailable.join(", ")));
    }
    lines.join("\n")
}

fn removal_notice(names: &[String]) -> String {
    format!("These tools are no longer available. Do not call them: {}.", names.join(", "))
}

/// A declared entry in its OpenAI shape: a tool or a namespace of function tools.
pub fn lower_entry(entry: &ToolEntry, custom: &HashMap<String, Custom>) -> Result<Value, AiError> {
    match entry {
        ToolEntry::Tool(tool) => lower_tool(tool, custom),
        ToolEntry::Namespace { name, description, tools } => {
            let description =
                description.clone().unwrap_or_else(|| format!("Tools in the {name} namespace."));
            let leaves = flatten_tools(tools);
            let lowered = leaves
                .iter()
                .filter_map(ToolEntry::definition)
                .map(|leaf| lower_function(NAME, leaf))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(
                json!({ "type": "namespace", "name": name, "description": description, "tools": lowered }),
            )
        }
    }
}

/// A tool with OpenAI's native forms: video reads and image generation pass through as declared.
fn lower_tool(tool: &ToolDefinition, custom: &HashMap<String, Custom>) -> Result<Value, AiError> {
    let native = tool.native.as_ref().and_then(|n| n.get("openai"));
    let kind = native.and_then(|n| n.get("type")).and_then(Value::as_str);
    if let Some(video) = native.filter(|_| kind == Some("video_read")) {
        let server = video.get("execution") == Some(&json!("server"));
        if server {
            return Ok(video.clone());
        }
        return Err(AiError::invalid_request(
            "OpenAI Responses video_read tool supports only server execution",
        ));
    }
    if let Some(image) = native.filter(|_| kind == Some("image_generation")) {
        if valid_image_tool(image) {
            return Ok(image.clone());
        }
        return Err(AiError::invalid_request(
            "OpenAI Responses image generation tool options are invalid",
        ));
    }
    match custom.get(&tool.name) {
        Some(definition) => Ok(lower_custom(tool, definition)),
        None => lower_function(NAME, tool),
    }
}

/// Whether an image generation tool's options are the ones OpenAI accepts.
fn valid_image_tool(options: &Value) -> bool {
    let one_of = |key: &str, values: &[&str]| match options.get(key) {
        None => true,
        Some(Value::String(value)) => values.contains(&value.as_str()),
        Some(_) => false,
    };
    let int_between = |key: &str, low: i64, high: i64| match options.get(key) {
        None => true,
        Some(value) => value.as_i64().is_some_and(|v| (low..=high).contains(&v)),
    };
    let size_ok = match options.get("size") {
        None => true,
        Some(Value::String(size)) => size == "auto" || valid_size(size),
        Some(_) => false,
    };
    one_of("action", &["auto", "generate", "edit"])
        && one_of("background", &["auto", "opaque", "transparent"])
        && one_of("input_fidelity", &["low", "high"])
        && int_between("output_compression", 0, 100)
        && one_of("output_format", &["png", "jpeg", "webp"])
        && int_between("partial_images", 0, i64::MAX)
        && one_of("quality", &["auto", "low", "medium", "high"])
        && size_ok
}

/// `{width}x{height}` with both sides positive.
fn valid_size(size: &str) -> bool {
    let Some((width, height)) = size.split_once('x') else {
        return false;
    };
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let positive = |text: &str| text.parse::<u64>().is_ok_and(|v| v > 0);
    number(width) && number(height) && positive(width) && positive(height)
}

/// The image generation tool the request names in a forced choice, when it is one.
pub fn image_choice(tools: &[ToolEntry], name: &str) -> bool {
    tools.iter().any(|entry| match entry {
        ToolEntry::Tool(tool) if tool.name == name => {
            tool.native.as_ref().and_then(|n| n.get("openai")).is_some_and(|native| {
                native.get("type").and_then(Value::as_str) == Some("image_generation")
                    && valid_image_tool(native)
            })
        }
        _ => false,
    })
}

/// The OpenAI tool choice: a named image tool is forced as the image generation tool.
pub fn lower_choice(
    choice: &ToolChoice,
    tools: &[ToolEntry],
    custom: &HashMap<String, Custom>,
) -> Value {
    match choice {
        ToolChoice::Tool { name, .. } if image_choice(tools, name) => {
            json!({ "type": "image_generation" })
        }
        other => super::tools::lower_choice(other, custom),
    }
}

/// Persistent reasoning's options, read from `reasoningMode`, `reasoningContext` and `contextManagement`.
pub fn reasoning_option(request: &Request, key: &str) -> Option<String> {
    request.native.as_ref()?.get(key)?.as_str().map(str::to_owned)
}

/// The `context_management` body field from the request's compaction settings.
pub fn context_management(request: &Request) -> Result<Option<Vec<Value>>, AiError> {
    let Some(value) = request.native.as_ref().and_then(|n| n.get("contextManagement")) else {
        return Ok(None);
    };
    let invalid = || AiError::invalid_request("OpenAI Responses contextManagement is malformed");
    let entries = value.as_array().ok_or_else(invalid)?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.get("type") != Some(&json!("compaction")) {
            return Err(invalid());
        }
        let mut item = Map::new();
        item.insert("type".to_owned(), json!("compaction"));
        match entry.get("compactThreshold") {
            None | Some(Value::Null) => {}
            Some(threshold) => {
                let number = threshold.as_i64().filter(|v| *v > 0).ok_or_else(invalid)?;
                item.insert("compact_threshold".to_owned(), json!(number));
            }
        }
        out.push(Value::Object(item));
    }
    Ok(Some(out))
}

/// Whether a request has any top-level native tool that the OpenAI layout keeps in `tools`.
pub fn is_hosted(tool: &ToolEntry) -> bool {
    matches!(tool, ToolEntry::Tool(tool) if tool.native.is_some())
}

/// The `prompt_cache_options` or `prompt_cache_retention` the cache lifetime asks for.
pub fn cache_ttl(ttl: Option<&str>) -> Option<(&'static str, Value)> {
    match ttl? {
        "24h" => Some(("prompt_cache_retention", json!("24h"))),
        other => Some(("prompt_cache_options", json!({ "ttl": other }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_gpt_major_version_behind_a_vendor_prefix() {
        assert_eq!(gpt_major("gpt-5.5"), Some(5));
        assert_eq!(gpt_major("openai/gpt-6-mini"), Some(6));
        assert_eq!(gpt_major("gpt-4o"), None);
        assert_eq!(gpt_major("gpt-4-turbo"), Some(4));
        assert_eq!(gpt_major("gpt-oss-120b"), None);
        assert_eq!(gpt_major("o3"), None);
    }

    #[test]
    fn accepts_only_positive_width_by_height_sizes() {
        assert!(valid_size("1024x1536"));
        assert!(!valid_size("1024"));
        assert!(!valid_size("0x512"));
        assert!(!valid_size("-1x512"));
        assert!(!valid_size("auto x512"));
    }
}
