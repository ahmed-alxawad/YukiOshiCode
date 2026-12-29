//! A model call as plain data, in the JSON shape the TypeScript package uses.

use serde::Deserialize;
use serde_json::{Map, Value};

pub type JsonObject = Map<String, Value>;
/// Provider data carried along with a part: provider name to that provider's fields.
pub type Native = Map<String, Value>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Request {
    pub model: Model,
    pub system: Vec<SystemPart>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolEntry>,
    pub tool_choice: Option<ToolChoice>,
    #[serde(flatten)]
    pub generation: Generation,
    pub native: Option<JsonObject>,
    pub http: Option<HttpOptions>,
    pub cache: Option<CachePolicy>,
    /// Stable key for provider-managed prompt caching.
    pub affinity: Option<String>,
    pub include_raw: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Generation {
    pub max_tokens: Option<serde_json::Number>,
    pub temperature: Option<serde_json::Number>,
    pub top_p: Option<serde_json::Number>,
    pub top_k: Option<serde_json::Number>,
    pub frequency_penalty: Option<serde_json::Number>,
    pub presence_penalty: Option<serde_json::Number>,
    pub seed: Option<serde_json::Number>,
    pub stop: Option<Vec<String>>,
}

impl Generation {
    pub fn max_tokens_u64(&self) -> Option<u64> {
        self.max_tokens.as_ref().and_then(serde_json::Number::as_u64)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Model {
    pub id: String,
    pub provider: String,
    /// The API's name on this provider, such as `messages` or `chat-completions`.
    pub api: String,
    /// The wire protocol, such as `anthropic-messages`.
    pub protocol: String,
    #[serde(rename = "baseURL")]
    pub base_url: Option<String>,
    pub path: Option<String>,
    /// The key this API files its provider data under, when it is not the provider id.
    pub metadata_key: Option<String>,
    pub query: Option<JsonObject>,
    pub options: Option<ModelOptions>,
    pub capabilities: Option<Capabilities>,
    pub compatibility: Option<Compatibility>,
    pub limits: Option<Limits>,
}

impl Model {
    pub fn metadata_key(&self) -> &str {
        self.metadata_key.as_deref().unwrap_or(&self.provider)
    }

    /// `provider/api`, the name errors give a model's API.
    pub fn route(&self) -> String {
        format!("{}/{}", self.provider, self.api)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelOptions {
    pub native: Option<JsonObject>,
    pub http: Option<HttpOptions>,
    #[serde(flatten)]
    pub generation: Generation,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HttpOptions {
    pub headers: Option<JsonObject>,
    pub query: Option<JsonObject>,
    pub body: Option<JsonObject>,
    /// `false`, milliseconds, or `{ total, headers, chunk }`.
    pub timeout: Option<Value>,
    pub encoding: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub tools: Option<ToolCapabilities>,
    pub reasoning: Option<ReasoningCapabilities>,
    /// `false` or an object with `implicit`, `affinity`, `explicit`.
    pub cache: Option<Value>,
    pub structured_output: Option<bool>,
    pub temperature: Option<bool>,
    pub top_p: Option<bool>,
    pub top_k: Option<bool>,
    pub system_updates: Option<bool>,
    pub store: Option<bool>,
    pub stream_usage: Option<bool>,
    pub service_tier: Option<Vec<String>>,
}

impl Capabilities {
    fn cache_field(&self, name: &str) -> Option<&Value> {
        self.cache.as_ref()?.get(name)
    }

    /// Whether the model takes request affinity in the body; `None` leaves it to the protocol.
    pub fn accepts_affinity(&self) -> Option<bool> {
        self.cache_field("affinity").and_then(Value::as_bool)
    }

    /// Inline cache markers: `true` or `{ ttl, maxBreakpoints, targets }`.
    pub fn explicit_cache(&self) -> Option<&Value> {
        self.cache_field("explicit").filter(|v| v.as_bool() != Some(false))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ToolCapabilities {
    pub supported: Option<bool>,
    pub strict: Option<bool>,
    pub choice: Option<Vec<String>>,
    pub search: Option<bool>,
    pub freeform: Option<Vec<String>>,
    pub updates: Option<Vec<ToolUpdate>>,
    #[serde(rename = "async")]
    pub is_async: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolUpdate {
    Add,
    Remove,
    Replace,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReasoningCapabilities {
    pub supported: Option<bool>,
    pub default: Option<Value>,
    pub toggle: Option<bool>,
    pub effort: Option<Vec<String>>,
    pub budget: Option<Value>,
    pub updates: Option<bool>,
    pub block_binding: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Compatibility {
    pub sanitizer: Option<String>,
    pub reasoning_field: Option<String>,
    pub require_reasoning: Option<bool>,
    pub max_tokens_field: Option<String>,
    pub require_finish_reason: Option<bool>,
    pub require_assistant_after_tool: Option<bool>,
    pub require_assistant_content: Option<bool>,
    pub zai_tool_stream: Option<bool>,
    pub require_signature: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub context: Option<u64>,
    pub input: Option<u64>,
    pub output: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CacheHint {
    /// `ephemeral` or `persistent`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub ttl: Option<String>,
}

/// `"auto"`, `"none"` or `{ tools, system, messages, ttl }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
pub struct CachePolicy(pub Value);

impl CachePolicy {
    pub fn is_none(&self) -> bool {
        self.0.as_str() == Some("none")
    }

    pub fn ttl(&self) -> Option<&str> {
        self.0.get("ttl")?.as_str()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SystemPart {
    pub text: String,
    pub cache: Option<CacheHint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    #[default]
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Message {
    pub id: Option<String>,
    pub role: Role,
    pub content: Vec<Part>,
    /// Only on system messages: tools added or removed at this point.
    pub tools: Option<ToolChanges>,
    pub native: Option<Native>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ToolChanges {
    pub add: Vec<ToolEntry>,
    pub remove: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum Part {
    Text {
        text: String,
        #[serde(default)]
        cache: Option<CacheHint>,
        #[serde(default)]
        native: Option<Native>,
    },
    Media(MediaPart),
    ToolCall(ToolCallPart),
    ToolResult(ToolResultPart),
    Reasoning {
        text: String,
        #[serde(default)]
        encrypted: Option<String>,
        #[serde(default)]
        cache: Option<CacheHint>,
        #[serde(default)]
        native: Option<Native>,
    },
    /// A provider's checkpoint: either `encrypted` or a summary `text` (null when it failed).
    Compaction {
        provider: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        encrypted: Option<String>,
        #[serde(default)]
        text: Option<String>,
    },
    Effort {
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        previous: Option<String>,
    },
}

impl Part {
    pub fn cache(&self) -> Option<&CacheHint> {
        match self {
            Self::Text { cache, .. } | Self::Reasoning { cache, .. } => cache.as_ref(),
            Self::Media(part) => part.cache.as_ref(),
            Self::ToolCall(part) => part.cache.as_ref(),
            Self::ToolResult(part) => part.cache.as_ref(),
            Self::Compaction { .. } | Self::Effort { .. } => None,
        }
    }

    /// The `type` string, for error messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Media(_) => "media",
            Self::ToolCall(_) => "tool-call",
            Self::ToolResult(_) => "tool-result",
            Self::Reasoning { .. } => "reasoning",
            Self::Compaction { .. } => "compaction",
            Self::Effort { .. } => "effort",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaPart {
    pub media: Media,
    pub filename: Option<String>,
    pub cache: Option<CacheHint>,
    pub native: Option<Native>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Media {
    pub source: MediaSource,
}

/// Where the content of an asset is. `Bytes` and `Base64` both hold base64 text.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum MediaSource {
    Bytes {
        data: String,
        media_type: String,
    },
    Base64 {
        data: String,
        media_type: String,
    },
    Url {
        url: String,
        #[serde(default)]
        media_type: Option<String>,
    },
    Ref {
        id: String,
        provider: String,
        #[serde(default)]
        media_type: Option<String>,
    },
}

impl Default for MediaSource {
    fn default() -> Self {
        Self::Base64 { data: String::new(), media_type: String::new() }
    }
}

impl Media {
    pub fn media_type(&self) -> Option<&str> {
        match &self.source {
            MediaSource::Bytes { media_type, .. } | MediaSource::Base64 { media_type, .. } => {
                Some(media_type)
            }
            MediaSource::Url { media_type, .. } | MediaSource::Ref { media_type, .. } => {
                media_type.as_deref()
            }
        }
    }

    /// The base64 payload of inline media.
    pub fn base64(&self) -> Option<&str> {
        match &self.source {
            MediaSource::Bytes { data, .. } | MediaSource::Base64 { data, .. } => Some(data),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolCallPart {
    pub id: String,
    pub name: String,
    pub namespace: Option<String>,
    pub input: Value,
    pub provider_executed: Option<bool>,
    pub cache: Option<CacheHint>,
    pub native: Option<Native>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultPart {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub namespace: Option<String>,
    pub result: ToolResult,
    /// Not final: the call is still running.
    #[serde(default)]
    pub running: Option<bool>,
    #[serde(default)]
    pub provider_executed: Option<bool>,
    #[serde(default)]
    pub cache: Option<CacheHint>,
    #[serde(default)]
    pub native: Option<Native>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum ToolResult {
    Json(#[serde(default)] Value),
    Text(#[serde(default)] Value),
    Error(#[serde(default)] Value),
    Content(Vec<ToolContent>),
}

#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ToolContent {
    Text {
        text: String,
    },
    /// `uri` is a data URL, a URL or raw base64; `mime` wins over a data-URL prefix.
    File {
        uri: String,
        mime: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ToolEntry {
    Tool(Box<ToolDefinition>),
    Namespace {
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        tools: Vec<ToolEntry>,
    },
}

impl ToolEntry {
    pub fn name(&self) -> &str {
        match self {
            Self::Tool(tool) => &tool.name,
            Self::Namespace { name, .. } => name,
        }
    }

    /// The definition of a plain tool; namespaces are flattened before protocols that lack them.
    pub fn definition(&self) -> Option<&ToolDefinition> {
        match self {
            Self::Tool(tool) => Some(tool),
            Self::Namespace { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: JsonObject,
    pub output_schema: Option<JsonObject>,
    pub freeform: Option<Value>,
    pub cache: Option<CacheHint>,
    pub native: Option<JsonObject>,
    #[serde(rename = "async")]
    pub is_async: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ToolChoice {
    Auto {
        #[serde(default)]
        disable_parallel_tool_use: Option<bool>,
    },
    None {
        #[serde(default)]
        disable_parallel_tool_use: Option<bool>,
    },
    Required {
        #[serde(default)]
        disable_parallel_tool_use: Option<bool>,
    },
    Tool {
        name: String,
        #[serde(default)]
        disable_parallel_tool_use: Option<bool>,
    },
}

impl ToolChoice {
    pub fn disable_parallel_tool_use(&self) -> Option<bool> {
        match self {
            Self::Auto { disable_parallel_tool_use }
            | Self::None { disable_parallel_tool_use }
            | Self::Required { disable_parallel_tool_use }
            | Self::Tool { disable_parallel_tool_use, .. } => *disable_parallel_tool_use,
        }
    }
}
