//! The Responses wire protocols over HTTP server-sent events: `open-responses`, the baseline
//! that Responses-compatible hosts serve, and `openai-responses`, OpenAI's extension of it.

mod body;
mod failure;
mod hosted;
mod input;
mod openai;
mod options;
mod reasoning;
mod stream;
mod tools;
mod usage;

use serde_json::Value;

use crate::error::AiError;
use crate::protocol::{Decoder, Protocol};
use crate::types::{Request, ToolUpdate};

/// Which of the two wire protocols a body or stream follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Open,
    OpenAi,
}

impl Flavor {
    /// The route id the protocol is registered under.
    pub fn route_id(self) -> &'static str {
        match self {
            Self::Open => "open-responses",
            Self::OpenAi => "openai-responses",
        }
    }

    /// The name errors and provider messages give this protocol.
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "Open Responses",
            Self::OpenAi => "OpenAI Responses",
        }
    }
}

/// The baseline Responses protocol that Responses-compatible hosts serve.
pub struct OpenResponses;

impl Protocol for OpenResponses {
    fn body(&self, request: &Request) -> Result<Value, AiError> {
        body::build(request, Flavor::Open)
    }

    fn decoder(&self, request: &Request) -> Box<dyn Decoder> {
        Box::new(stream::ResponsesDecoder::new(request, Flavor::Open))
    }

    fn native_keys(&self) -> &'static [&'static str] {
        &options::KEYS
    }

    fn supports_effort_updates(&self, request: &Request) -> bool {
        request
            .model
            .capabilities
            .as_ref()
            .and_then(|c| c.reasoning.as_ref())
            .and_then(|r| r.updates)
            == Some(true)
    }
}

/// OpenAI's extensions to the Responses protocol: hosted tools, in-place tool updates,
/// persistent reasoning and namespaces.
pub struct OpenAiResponses;

impl Protocol for OpenAiResponses {
    fn body(&self, request: &Request) -> Result<Value, AiError> {
        body::build(request, Flavor::OpenAi)
    }

    fn decoder(&self, request: &Request) -> Box<dyn Decoder> {
        Box::new(stream::ResponsesDecoder::new(request, Flavor::OpenAi))
    }

    fn native_keys(&self) -> &'static [&'static str] {
        &openai::NATIVE_KEYS
    }

    fn namespaces(&self) -> bool {
        true
    }

    fn async_tools(&self) -> bool {
        true
    }

    fn supports_effort_updates(&self, request: &Request) -> bool {
        openai::supports_effort_updates(request)
    }

    fn tool_update_kinds(&self) -> &'static [ToolUpdate] {
        &[ToolUpdate::Add, ToolUpdate::Remove, ToolUpdate::Replace]
    }

    fn tool_update_placeable(&self, request: &Request, _index: usize) -> bool {
        openai::declares_in_place(request)
    }
}
