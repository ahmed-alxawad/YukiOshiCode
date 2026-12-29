//! Content parts of Chat messages: text with cache markers, inline media and tool files.

use serde_json::{Value, json};

use crate::error::AiError;
use crate::shared::data_url;
use crate::types::{CacheHint, Media, MediaSource, ToolContent};

/// Cache markers this request may place: at most four per body, and only when the model takes markers.
pub struct CacheBudget {
    enabled: bool,
    remaining: usize,
}

impl CacheBudget {
    pub fn new(enabled: bool) -> Self {
        Self { enabled, remaining: 4 }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// The `cache_control` for a part; spends one breakpoint, or none once the budget is gone.
    pub fn control(&mut self, hint: Option<&CacheHint>) -> Option<Value> {
        let hint = hint?;
        if !self.enabled || self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let mut control = json!({ "type": "ephemeral" });
        if let Some(ttl) = &hint.ttl {
            control["ttl"] = json!(ttl);
        }
        Some(control)
    }
}

/// A text part as Chat sends it: a plain text object, with `cache_control` when marked.
pub fn text_part(text: &str, cache: Option<Value>) -> Value {
    match cache {
        Some(control) => json!({ "type": "text", "text": text, "cache_control": control }),
        None => json!({ "type": "text", "text": text }),
    }
}

/// Media as the sendable pieces of the source: inline base64 or a remote URL.
pub enum Asset<'a> {
    Inline { media_type: String, base64: &'a str },
    Url(&'a str),
}

impl<'a> Asset<'a> {
    pub fn from_media(media: &'a Media) -> Option<Self> {
        match &media.source {
            MediaSource::Bytes { data, media_type } | MediaSource::Base64 { data, media_type } => {
                Some(Self::Inline { media_type: media_type.to_ascii_lowercase(), base64: data })
            }
            MediaSource::Url { url, .. } => Some(Self::Url(url)),
            MediaSource::Ref { .. } => None,
        }
    }

    /// A tool-result file: a data URL, a remote URL or bare base64, with the declared MIME type.
    pub fn from_tool_file(uri: &'a str, mime: &str) -> Self {
        if let Some((_, base64)) = parse_data_url(uri) {
            return Self::Inline { media_type: mime.to_ascii_lowercase(), base64 };
        }
        if uri.contains("://") {
            return Self::Url(uri);
        }
        Self::Inline { media_type: mime.to_ascii_lowercase(), base64: uri }
    }

    pub fn data_url(&self) -> Option<String> {
        match self {
            Self::Inline { media_type, base64 } => Some(data_url(media_type, base64)),
            Self::Url(_) => None,
        }
    }
}

/// `data:<mime>[;params];base64,<data>`, case-insensitive on `base64`, as the TypeScript pattern reads it.
fn parse_data_url(uri: &str) -> Option<(&str, &str)> {
    let rest = uri.strip_prefix("data:")?;
    let comma = rest.find(',')?;
    let (head, data) = (&rest[..comma], &rest[comma + 1..]);
    let mime_end = head.find([';', ',']).unwrap_or(head.len());
    let mime = &head[..mime_end];
    let params = &head[mime_end..];
    if mime.is_empty() || !params.to_ascii_lowercase().ends_with(";base64") {
        return None;
    }
    Some((mime, data))
}

/// The error for a request-side asset that must be inline (bytes or base64).
pub fn inline_required(route: &str, source: &str) -> AiError {
    AiError::invalid_request(format!(
        "{route} requires inline media (bytes or base64); {source} sources must be materialized first"
    ))
}

/// Audio format name Chat uses: the MIME subtype without `x-`, `mpeg` as `mp3`, WAV variants as `wav`.
pub fn audio_format(media_type: &str) -> String {
    let subtype =
        media_type.strip_prefix("audio/").unwrap_or("").split(';').next().unwrap_or("").trim();
    let subtype = subtype.strip_prefix("x-").unwrap_or(subtype);
    match subtype {
        "mpeg" => "mp3".to_owned(),
        "wave" | "vnd.wave" => "wav".to_owned(),
        other => other.to_owned(),
    }
}

/// Lowers one inline or URL asset into a Chat content part, per its kind.
pub fn media_part(
    route: &str,
    asset: &Asset<'_>,
    media_type: &str,
    filename: Option<&str>,
) -> Result<Value, AiError> {
    let lower = media_type.to_ascii_lowercase();
    if media_kind(&lower) == "audio" {
        return audio_part(route, asset);
    }
    if lower == "application/pdf" {
        let file_data = asset.data_url().ok_or_else(|| inline_required(route, "url"))?;
        return Ok(json!({
            "type": "file",
            "file": { "filename": filename.unwrap_or("document.pdf"), "file_data": file_data }
        }));
    }
    let kind = media_kind(&lower);
    if kind != "image" && kind != "video" {
        return Err(AiError::invalid_request(format!(
            "OpenAI Chat does not support media type {media_type}"
        )));
    }
    let url = match asset {
        Asset::Url(url) => (*url).to_owned(),
        Asset::Inline { .. } => asset.data_url().unwrap_or_default(),
    };
    if kind == "video" {
        Ok(json!({ "type": "video_url", "video_url": { "url": url } }))
    } else {
        Ok(json!({ "type": "image_url", "image_url": { "url": url } }))
    }
}

/// The kind of a MIME type, as the TypeScript media kinds name it.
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

/// Audio as raw base64 with a format name; the inline payload is required.
pub fn audio_part(route: &str, asset: &Asset<'_>) -> Result<Value, AiError> {
    match asset {
        Asset::Inline { media_type, base64 } => Ok(json!({
            "type": "input_audio",
            "input_audio": { "data": base64, "format": audio_format(media_type) }
        })),
        Asset::Url(_) => Err(inline_required(route, "url")),
    }
}

/// A tool result's file content as a Chat part, for the tool message's follow-up user message.
pub fn tool_file_part(route: &str, file: &ToolContent) -> Result<Value, AiError> {
    let ToolContent::File { uri, mime, .. } = file else {
        return Err(AiError::invalid_request(format!("{route} tool files need a file content")));
    };
    let asset = Asset::from_tool_file(uri, mime);
    media_part(route, &asset, mime, None)
}
