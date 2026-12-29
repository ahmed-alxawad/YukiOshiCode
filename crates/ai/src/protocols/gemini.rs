//! The `gemini` wire protocol: `generateContent` over server-sent events, as Google's Gemini API
//! and Vertex serve it.

mod body;
mod contents;
mod finish;
mod frame;
mod ids;
mod media;
mod options;
mod part;
mod stream;
mod usage;

#[cfg(test)]
mod tests;

use serde_json::Value;

use crate::error::AiError;
use crate::protocol::{Decoder, Protocol};
use crate::types::{JsonObject, Request};

/// The API root when a provider does not name its own.
pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Native option keys the body builder reads; any other key is merged under `generationConfig`.
const NATIVE_KEYS: [&str; 4] = ["cachedContent", "safetySettings", "serviceTier", "thinkingConfig"];

/// Vertex adds `labels` to the keys it reads.
const VERTEX_NATIVE_KEYS: [&str; 5] =
    ["cachedContent", "safetySettings", "serviceTier", "thinkingConfig", "labels"];

pub struct Gemini;

impl Protocol for Gemini {
    fn body(&self, request: &Request) -> Result<Value, AiError> {
        body::build(request).map(Value::Object)
    }

    fn decoder(&self, request: &Request) -> Box<dyn Decoder> {
        Box::new(stream::GeminiDecoder::new(request))
    }

    fn native_keys(&self) -> &'static [&'static str] {
        &NATIVE_KEYS
    }

    fn native_field(&self) -> Option<&'static str> {
        Some("generationConfig")
    }

    fn sanitizer(&self) -> Option<&'static str> {
        Some("gemini")
    }
}

/// Vertex's Gemini route: the same body, with the service tier sent as a header and `labels`
/// kept as a body field.
pub struct GeminiVertex;

impl Protocol for GeminiVertex {
    fn body(&self, request: &Request) -> Result<Value, AiError> {
        let mut body = body::build(request)?;
        body.remove("serviceTier");
        if let Some(labels) = vertex_labels(request) {
            body.insert("labels".to_owned(), labels);
        }
        Ok(Value::Object(body))
    }

    fn decoder(&self, request: &Request) -> Box<dyn Decoder> {
        Gemini.decoder(request)
    }

    fn headers(&self, request: &Request) -> Vec<(String, String)> {
        service_tier(request)
            .map(|tier| vec![("x-vertex-ai-llm-shared-request-type".to_owned(), tier.to_owned())])
            .unwrap_or_default()
    }

    fn native_keys(&self) -> &'static [&'static str] {
        &VERTEX_NATIVE_KEYS
    }

    fn native_field(&self) -> Option<&'static str> {
        Some("generationConfig")
    }

    fn sanitizer(&self) -> Option<&'static str> {
        Some("gemini")
    }
}

fn service_tier(request: &Request) -> Option<&str> {
    request.native.as_ref()?.get("serviceTier")?.as_str()
}

/// Only string values survive; an object with none still counts as labels, as in TypeScript.
fn vertex_labels(request: &Request) -> Option<Value> {
    let labels: &JsonObject = request.native.as_ref()?.get("labels")?.as_object()?;
    let kept: JsonObject = labels
        .iter()
        .filter(|(_, value)| value.is_string())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some(Value::Object(kept))
}
