//! What a wire protocol has to provide, and the steps every request goes through.

use serde_json::Value;

use crate::error::AiError;
use crate::event::Event;
use crate::types::{JsonObject, Request, ToolUpdate};

/// One wire protocol: builds the request body and decodes the streamed answer.
pub trait Protocol: Send + Sync {
    /// Builds the provider body. `request` has already been through [`crate::prepare`].
    fn body(&self, request: &Request) -> Result<Value, AiError>;

    fn decoder(&self, request: &Request) -> Box<dyn Decoder>;

    /// Headers this protocol adds, such as beta flags. The request's own headers win.
    fn headers(&self, _request: &Request) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Keys of `native` options the body builder handles; others are sent as written.
    fn native_keys(&self) -> &'static [&'static str];

    /// The body field unknown `native` keys merge into, instead of the top level.
    fn native_field(&self) -> Option<&'static str> {
        None
    }

    /// Tool schema rules of this protocol: `gemini`, `moonshot` or `none`.
    fn sanitizer(&self) -> Option<&'static str> {
        None
    }

    /// Whether the body carries tool namespaces itself; otherwise names are flattened.
    fn namespaces(&self) -> bool {
        false
    }

    fn async_tools(&self) -> bool {
        false
    }

    fn supports_effort_updates(&self, _request: &Request) -> bool {
        false
    }

    /// Tool changes the body can send in place of a change marker.
    fn tool_update_kinds(&self) -> &'static [ToolUpdate] {
        &[]
    }

    fn tool_update_placeable(&self, _request: &Request, _index: usize) -> bool {
        true
    }

    /// Whether `[DONE]` is part of the stream the decoder sees.
    fn keeps_done(&self) -> bool {
        false
    }
}

/// The state of one streamed answer.
pub trait Decoder: Send {
    /// Takes the `data:` text of one server-sent event.
    fn push(&mut self, data: &str, out: &mut Vec<Event>) -> Result<(), AiError>;

    /// The stream ended.
    fn halt(&mut self, _out: &mut Vec<Event>) -> Result<(), AiError> {
        Ok(())
    }

    /// The answer is complete although the connection may stay open.
    fn done(&self) -> bool {
        false
    }
}

/// A request ready to send.
pub struct Compiled {
    /// The request after options, history rules and cache policy were applied.
    pub request: Request,
    pub body: Value,
}

/// Turns a request into the body the provider receives.
pub fn compile(protocol: &dyn Protocol, request: Request) -> Result<Compiled, AiError> {
    let request = crate::prepare::prepare(protocol, request)?;
    let body = protocol.body(&request)?;
    let body = with_native(protocol, &request, body);
    Ok(Compiled { request, body })
}

/// Merges the request's unhandled `native` keys under the body; fields the protocol set win.
/// `http.body` is applied later, when the body is encoded.
fn with_native(protocol: &dyn Protocol, request: &Request, mut body: Value) -> Value {
    let Some(native) = &request.native else {
        return body;
    };
    let unknown: JsonObject = native
        .iter()
        .filter(|(key, _)| !protocol.native_keys().contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if unknown.is_empty() {
        return body;
    }
    let target = match protocol.native_field() {
        None => Some(&mut body),
        Some(field) => body
            .as_object_mut()
            .map(|object| object.entry(field).or_insert_with(|| Value::Object(JsonObject::new()))),
    };
    if let Some(target) = target {
        let mut merged = Value::Object(unknown);
        crate::shared::merge_json(&mut merged, std::mem::take(target));
        *target = merged;
    }
    body
}
