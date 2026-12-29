//! Media in Gemini parts: inline data, or a file the provider already holds.

use serde_json::{Value, json};

use crate::error::AiError;
use crate::types::MediaSource;

const OCTET_STREAM: &str = "application/octet-stream";
/// The provider whose file references Gemini can send back.
const PROVIDER: &str = "google";

/// Where the bytes of one asset are.
enum Source<'a> {
    Inline(&'a str),
    Url(&'a str),
    Reference { provider: &'a str, id: &'a str },
}

/// Lowers one media part of a user or assistant message.
pub fn lower_media(source: &MediaSource) -> Result<Value, AiError> {
    match source {
        MediaSource::Bytes { data, media_type } | MediaSource::Base64 { data, media_type } => {
            lower(media_type, Source::Inline(data))
        }
        MediaSource::Url { url, media_type } => {
            lower(media_type.as_deref().unwrap_or(OCTET_STREAM), Source::Url(url))
        }
        MediaSource::Ref { id, provider, media_type } => {
            lower(media_type.as_deref().unwrap_or(OCTET_STREAM), Source::Reference { provider, id })
        }
    }
}

/// Lowers a file a tool returned. A `gs://` video is a file reference; a data URL, a URL or raw
/// base64 is inline or fetched, and the declared MIME type wins over a data URL's.
pub fn lower_tool_file(uri: &str, mime: &str) -> Result<Value, AiError> {
    if is_video(mime) && uri.starts_with("gs://") {
        return lower(mime, Source::Reference { provider: PROVIDER, id: uri });
    }
    let source = match data_url_payload(uri) {
        Some(data) => Source::Inline(data),
        None if uri.contains("://") => Source::Url(uri),
        None => Source::Inline(uri),
    };
    lower(mime, source)
}

/// The `base64` asset a generated image or audio clip is sent as.
pub fn base64_asset(media_type: &str, data: &str) -> Value {
    json!({ "source": { "type": "base64", "data": data, "mediaType": media_type } })
}

fn lower(media_type: &str, source: Source<'_>) -> Result<Value, AiError> {
    if let Some(file_uri) = file_uri(media_type, &source) {
        return Ok(json!({ "fileData": { "mimeType": media_type, "fileUri": file_uri } }));
    }
    match source {
        Source::Inline(data) => {
            Ok(json!({ "inlineData": { "mimeType": media_type, "data": data } }))
        }
        Source::Url(_) => Err(inline_required("url")),
        Source::Reference { .. } => Err(inline_required("ref")),
    }
}

/// A video at an http(s) URL, or this provider's own reference, goes by file URI.
fn file_uri<'a>(media_type: &str, source: &Source<'a>) -> Option<&'a str> {
    match *source {
        Source::Url(url) if is_video(media_type) && is_http_url(url) => Some(url),
        Source::Reference { provider, id } if provider == PROVIDER => Some(id),
        _ => None,
    }
}

fn is_video(media_type: &str) -> bool {
    media_type.to_ascii_lowercase().starts_with("video/")
}

fn is_http_url(url: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|scheme| url.get(..scheme.len()).is_some_and(|head| head.eq_ignore_ascii_case(scheme)))
}

/// The base64 payload of `data:<type>;base64,<data>`, the pattern the TypeScript package reads.
fn data_url_payload(uri: &str) -> Option<&str> {
    let rest = uri.strip_prefix("data:")?;
    let (head, data) = rest.split_once(',')?;
    let type_end = head.find(';').unwrap_or(head.len());
    if type_end == 0 {
        return None;
    }
    head[type_end..].to_ascii_lowercase().ends_with(";base64").then_some(data)
}

fn inline_required(kind: &str) -> AiError {
    AiError::invalid_request(format!(
        "Gemini requires inline media (bytes or base64); {kind} sources must be materialized first"
    ))
}
