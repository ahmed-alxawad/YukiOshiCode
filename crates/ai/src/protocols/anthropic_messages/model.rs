//! What the Claude model in a request is, read from its id, and what it accepts.

use serde_json::Value;

use crate::types::{Model, Request};

/// The keys a request is filed under: the provider itself, and the key its provider data
/// (`native`) is kept under.
#[derive(Debug, Clone, Copy)]
pub struct Keys<'a> {
    pub provider: &'a str,
    pub metadata: &'a str,
}

/// The keys of a request. The metadata key is the provider id until the shared model carries
/// the API's own key (the TypeScript `api.metadataKey`).
pub fn keys(request: &Request) -> Keys<'_> {
    let provider = request.model.provider.as_str();
    Keys { provider, metadata: request.model.metadata_key() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeVersion {
    pub family: String,
    pub major: u32,
    pub minor: u32,
}

/// Reads `claude-<family>-<major>[.<minor>]` from a model id. Gateway namespaces and Vertex
/// suffixes are accepted; a snapshot date is not read as a minor version.
pub fn claude_version(id: &str) -> Option<ClaudeVersion> {
    let lower = id.to_ascii_lowercase();
    lower.match_indices("claude-").find_map(|(at, _)| {
        let starts_name = at == 0 || matches!(lower.as_bytes()[at - 1], b'.' | b'/');
        if starts_name { parse_version(&lower[at + "claude-".len()..]) } else { None }
    })
}

pub fn claude_at_least(id: &str, major: u32, minor: u32) -> bool {
    claude_version(id).is_some_and(|v| v.major > major || (v.major == major && v.minor >= minor))
}

fn parse_version(rest: &str) -> Option<ClaudeVersion> {
    let bytes = rest.as_bytes();
    let family_len = bytes.iter().take_while(|b| b.is_ascii_lowercase()).count();
    if family_len == 0 || bytes.get(family_len) != Some(&b'-') {
        return None;
    }
    let after = &rest[family_len + 1..];
    let major_len = digit_count(after);
    if major_len == 0 {
        return None;
    }
    let major = after[..major_len].parse().ok()?;
    let minor = minor_version(&after[major_len..])?;
    Some(ClaudeVersion { family: rest[..family_len].to_owned(), major, minor })
}

/// The minor part after the major number: `.N` or `-N`, one or two digits, followed by the
/// end of the id or a `-`, `:` or `@`. Anything else reads as no minor version.
fn minor_version(tail: &str) -> Option<u32> {
    let bytes = tail.as_bytes();
    if matches!(bytes.first(), Some(b'.' | b'-')) {
        let digits = digit_count(&tail[1..]).min(2);
        for len in (1..=digits).rev() {
            if is_terminator(bytes.get(1 + len)) {
                return tail[1..1 + len].parse().ok();
            }
        }
    }
    is_terminator(bytes.first()).then_some(0)
}

fn is_terminator(byte: Option<&u8>) -> bool {
    matches!(byte, None | Some(b'-' | b':' | b'@'))
}

fn digit_count(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

fn capabilities(model: &Model) -> Option<&crate::types::Capabilities> {
    model.capabilities.as_ref()
}

/// Whether the model takes mid-conversation system messages. Opus 4.8 and Claude 5 do.
pub fn supports_native_system_updates(request: &Request) -> bool {
    if let Some(flag) = capabilities(&request.model).and_then(|c| c.system_updates) {
        return flag;
    }
    match claude_version(&request.model.id) {
        None => false,
        Some(v) if v.family == "opus" && v.major == 4 => v.minor >= 8,
        Some(v) => v.major >= 5,
    }
}

/// Per-turn effort starts with Opus 5 and Claude 5.1. Thinking that is off has no effort.
pub fn supports_effort_updates(request: &Request) -> bool {
    if thinking_is_off(request.native.as_ref().and_then(|n| n.get("thinking"))) {
        return false;
    }
    if let Some(flag) =
        capabilities(&request.model).and_then(|c| c.reasoning.as_ref()).and_then(|r| r.updates)
    {
        return flag;
    }
    match claude_version(&request.model.id) {
        None => false,
        Some(v) if v.family == "opus" && v.major >= 5 => true,
        Some(v) => v.major > 5 || (v.major == 5 && v.minor >= 1),
    }
}

/// Whether the model keeps thinking blocks bound to their prefix. Claude 5.1 and later do.
pub fn supports_thinking_binding(model: &Model) -> bool {
    capabilities(model)
        .and_then(|c| c.reasoning.as_ref())
        .and_then(|r| r.block_binding)
        .unwrap_or_else(|| claude_at_least(&model.id, 5, 1))
}

/// Thinking types that switch thinking off.
pub fn thinking_is_off(thinking: Option<&Value>) -> bool {
    matches!(
        thinking.and_then(|t| t.get("type")).and_then(Value::as_str),
        Some("disabled" | "between_tools")
    )
}

/// Whether a thinking block without a usable signature must be left out of the request.
/// Some compatible hosts stream an empty signature and take it back; others reject it.
pub fn require_thinking_signature(request: &Request, signature: Option<&str>) -> bool {
    if let Some(required) = request.model.compatibility.as_ref().and_then(|c| c.require_signature) {
        return required;
    }
    if signature == Some("") {
        return false;
    }
    !is_signature_free_host(&request.model)
}

/// Hosts known to take thinking back without a signature.
fn is_signature_free_host(model: &Model) -> bool {
    let provider = model.provider.to_ascii_lowercase();
    let id = model.id.to_ascii_lowercase();
    let base_url = model.base_url.as_deref().unwrap_or_default().to_ascii_lowercase();
    let moonshot = provider == "kimi-for-coding"
        || provider == "moonshotai"
        || provider == "moonshotai-cn"
        || id.starts_with("kimi-")
        || base_url.contains("api.kimi.com/coding")
        || base_url.contains("api.moonshot.ai/anthropic")
        || base_url.contains("api.moonshot.cn/anthropic");
    let xiaomi =
        provider.contains("xiaomi") || id.contains("mimo") || base_url.contains("xiaomimimo.com");
    let other = id.starts_with("qwen") || id.starts_with("minimax-");
    moonshot || xiaomi || other
}
