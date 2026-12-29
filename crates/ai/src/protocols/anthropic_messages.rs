//! The `anthropic-messages` wire protocol: the Messages request body and its streamed answer.

mod betas;
mod blocks;
mod body;
mod errors;
mod media;
mod messages;
mod model;
mod options;
mod stream;
#[cfg(test)]
mod tests;
mod usage;

use serde_json::Value;

use crate::error::AiError;
use crate::protocol::{Decoder, Protocol};
use crate::types::{Request, ToolUpdate};

/// The route name every error of this protocol carries.
pub const ROUTE: &str = "anthropic-messages";

/// The `native` keys the body builder reads. Other keys are merged into the body as written.
const NATIVE_KEYS: &[&str] = &[
    "contextManagement",
    "thinking",
    "effort",
    "service_tier",
    "serviceTier",
    "speed",
    "metadata",
    "container",
    "inference_geo",
    "inferenceGeo",
    "cache_control",
    "cacheControl",
    "output_config",
    "outputConfig",
];

const TOOL_UPDATES: &[ToolUpdate] = &[ToolUpdate::Add, ToolUpdate::Remove, ToolUpdate::Replace];

pub struct AnthropicMessages;

impl Protocol for AnthropicMessages {
    fn body(&self, request: &Request) -> Result<Value, AiError> {
        body::build(request)
    }

    fn decoder(&self, request: &Request) -> Box<dyn Decoder> {
        Box::new(stream::Stream::new(request))
    }

    fn headers(&self, request: &Request) -> Vec<(String, String)> {
        betas::headers(request)
    }

    fn native_keys(&self) -> &'static [&'static str] {
        NATIVE_KEYS
    }

    fn supports_effort_updates(&self, request: &Request) -> bool {
        model::supports_effort_updates(request)
    }

    fn tool_update_kinds(&self) -> &'static [ToolUpdate] {
        TOOL_UPDATES
    }

    fn tool_update_placeable(&self, request: &Request, index: usize) -> bool {
        messages::tool_update_placeable(request, index)
    }
}
