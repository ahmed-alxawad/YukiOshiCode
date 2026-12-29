//! Lowers media into Anthropic image, document and video blocks.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::AiError;
use crate::types::{JsonObject, MediaPart, MediaSource, Native};

use super::blocks::obj;
use super::errors::invalid_option;
use super::model::Keys;

/// Where an asset's bytes or reference are.
pub enum Source<'a> {
    /// Base64 text.
    Inline(&'a str),
    Url(&'a str),
    Reference {
        id: &'a str,
        provider: &'a str,
    },
}

/// A media asset borrowed from the request, so no bytes are copied before they are encoded.
pub struct Asset<'a> {
    pub media_type: &'a str,
    pub source: Source<'a>,
    pub filename: Option<&'a str>,
    pub native: Option<&'a Native>,
}

impl<'a> Asset<'a> {
    pub fn from_part(part: &'a MediaPart) -> Self {
        let (media_type, source) = match &part.media.source {
            MediaSource::Bytes { data, media_type } | MediaSource::Base64 { data, media_type } => {
                (media_type.as_str(), Source::Inline(data))
            }
            MediaSource::Url { url, media_type } => {
                (media_type.as_deref().unwrap_or_default(), Source::Url(url))
            }
            MediaSource::Ref { id, provider, media_type } => {
                (media_type.as_deref().unwrap_or_default(), Source::Reference { id, provider })
            }
        };
        Self {
            media_type,
            source,
            filename: part.filename.as_deref().filter(|name| !name.is_empty()),
            native: part.native.as_ref(),
        }
    }

    /// A file a tool returned: a data URL, a URL or raw base64. The declared MIME type wins.
    pub fn from_tool_file(uri: &'a str, mime: &'a str, name: Option<&'a str>) -> Self {
        let source = match uri.strip_prefix("data:") {
            Some(rest) => Source::Inline(rest.split_once(',').map_or("", |(_, data)| data)),
            None if uri.contains("://") => Source::Url(uri),
            None => Source::Inline(uri),
        };
        Self {
            media_type: mime,
            source,
            filename: name.filter(|name| !name.is_empty()),
            native: None,
        }
    }
}

/// The per-part options a caller sets under the provider's `native` key.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct MediaOptions {
    #[serde(default)]
    file_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    citations: Option<Citations>,
    #[serde(default)]
    transformations: Option<Transformations>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Citations {
    enabled: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct Transformations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oversized_image: Option<String>,
}

impl MediaOptions {
    fn read(native: Option<&Native>, provider: &str) -> Result<Self, AiError> {
        let fields =
            native.and_then(|native| native.get(provider)).cloned().unwrap_or_else(|| json!({}));
        let options: Self = serde_json::from_value(fields)
            .map_err(|error| invalid_option("media", &error.to_string()))?;
        let mode = options.transformations.as_ref().and_then(|t| t.oversized_image.as_deref());
        if mode.is_some_and(|mode| mode != "downsize" && mode != "error") {
            return Err(invalid_option(
                "media.transformations.oversized_image",
                "must be downsize or error",
            ));
        }
        Ok(options)
    }
}

/// The lowering of one asset: its options, filename and cache marker.
struct Frame<'a> {
    options: &'a MediaOptions,
    filename: Option<&'a str>,
    cache: Option<Value>,
}

impl Frame<'_> {
    fn finish(&self, mut block: JsonObject) -> Value {
        if let Some(cache) = &self.cache {
            block.insert("cache_control".to_owned(), cache.clone());
        }
        Value::Object(block)
    }

    fn image(&self, source: Value) -> Value {
        let mut block = obj([("type", json!("image")), ("source", source)]);
        if let Some(transformations) = &self.options.transformations {
            block.insert(
                "transformations".to_owned(),
                serde_json::to_value(transformations).unwrap_or(Value::Null),
            );
        }
        self.finish(block)
    }

    fn document(&self, source: Value) -> Value {
        let mut block = obj([("type", json!("document")), ("source", source)]);
        let title = self.options.title.as_deref().or(self.filename);
        if let Some(title) = title {
            block.insert("title".to_owned(), json!(title));
        }
        if let Some(context) = &self.options.context {
            block.insert("context".to_owned(), json!(context));
        }
        if let Some(citations) = &self.options.citations {
            block.insert("citations".to_owned(), json!({ "enabled": citations.enabled }));
        }
        self.finish(block)
    }

    /// Images are image blocks; anything else is a document.
    fn by_kind(&self, mime: &str, source: Value) -> Value {
        if mime.starts_with("image/") { self.image(source) } else { self.document(source) }
    }
}

/// Lowers one asset to a content block. `cache` is the marker to put on it, if any.
pub fn lower(asset: &Asset<'_>, keys: Keys<'_>, cache: Option<Value>) -> Result<Value, AiError> {
    let mime = asset.media_type.to_ascii_lowercase();
    if mime.starts_with("video/") {
        return video(asset, keys, &mime, cache);
    }
    let options = MediaOptions::read(asset.native, keys.metadata)?;
    let frame = Frame { options: &options, filename: asset.filename, cache };
    if let Some(file_id) = options.file_id.as_deref().filter(|id| !id.is_empty()) {
        return Ok(frame.by_kind(&mime, json!({ "type": "file", "file_id": file_id })));
    }
    if let Some(block) = remote(asset, &mime, &frame) {
        return Ok(block);
    }
    inline(asset, &mime, &frame)
}

/// An `http(s)` URL the provider fetches itself: images and PDFs only.
fn remote(asset: &Asset<'_>, mime: &str, frame: &Frame<'_>) -> Option<Value> {
    let Source::Url(url) = asset.source else {
        return None;
    };
    let url = url.trim();
    if !is_http_url(url) {
        return None;
    }
    let source = json!({ "type": "url", "url": url });
    if mime.starts_with("image/") {
        Some(frame.image(source))
    } else if mime == "application/pdf" {
        Some(frame.document(source))
    } else {
        None
    }
}

fn is_http_url(url: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|scheme| url.get(..scheme.len()).is_some_and(|head| head.eq_ignore_ascii_case(scheme)))
}

/// Inline base64: plain text becomes a text document, PDFs and images go as base64 sources.
fn inline(asset: &Asset<'_>, mime: &str, frame: &Frame<'_>) -> Result<Value, AiError> {
    let Source::Inline(data) = asset.source else {
        return Err(inline_required(asset));
    };
    if mime == "text/plain" {
        let text = decode_base64_text(data);
        return Ok(
            frame.document(json!({ "type": "text", "media_type": "text/plain", "data": text }))
        );
    }
    if asset.media_type == "application/pdf" {
        return Ok(frame
            .document(json!({ "type": "base64", "media_type": "application/pdf", "data": data })));
    }
    if !asset.media_type.starts_with("image/") {
        return Err(AiError::invalid_request(format!(
            "Anthropic Messages does not support media type {}",
            asset.media_type
        )));
    }
    Ok(frame.image(json!({ "type": "base64", "media_type": asset.media_type, "data": data })))
}

fn inline_required(asset: &Asset<'_>) -> AiError {
    let kind = match asset.source {
        Source::Url(_) => "url",
        Source::Reference { .. } => "ref",
        Source::Inline(_) => "inline",
    };
    AiError::invalid_request(format!(
        "Anthropic Messages requires inline media (bytes or base64); {kind} sources must be materialized first"
    ))
}

/// A video, sent inline, by URL, or by a file reference of this provider.
fn video(
    asset: &Asset<'_>,
    keys: Keys<'_>,
    mime: &str,
    cache: Option<Value>,
) -> Result<Value, AiError> {
    let provider = keys.provider;
    let source = match asset.source {
        Source::Inline(data) => json!({ "type": "base64", "media_type": mime, "data": data }),
        Source::Url(url) => json!({ "type": "url", "url": url }),
        Source::Reference { id, provider: owner } if owner == provider => reference_source(id),
        Source::Reference { id, provider: owner } => {
            return Err(AiError::invalid_request(format!(
                "Messages video accepts inline bytes, data URLs, http(s) URLs, and {provider} references; got {owner}:{id}"
            )));
        }
    };
    let mut block = obj([("type", json!("video")), ("source", source)]);
    if let Some(cache) = cache {
        block.insert("cache_control".to_owned(), cache);
    }
    Ok(Value::Object(block))
}

fn reference_source(id: &str) -> Value {
    if id.contains("://") {
        json!({ "type": "url", "url": id })
    } else {
        json!({ "type": "file", "file_id": id })
    }
}

/// Decodes base64 to text the way Node's `Buffer` does: stop at `=`, skip other characters,
/// and replace invalid UTF-8 with U+FFFD.
pub fn decode_base64_text(data: &str) -> String {
    let mut bytes = Vec::with_capacity(data.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in data.bytes() {
        if byte == b'=' {
            break;
        }
        let Some(value) = base64_value(byte) else {
            continue;
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push(((buffer >> bits) & 0xFF) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}
