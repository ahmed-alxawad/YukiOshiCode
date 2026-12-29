//! The wire protocols.

pub mod anthropic_messages;
pub mod freeform;
pub mod gemini;
pub mod open_responses;
pub mod openai_chat;

use crate::protocol::Protocol;

/// The protocol for a model's `protocol` name.
pub fn for_id(id: &str) -> Option<&'static dyn Protocol> {
    match id {
        "anthropic-messages" => Some(&anthropic_messages::AnthropicMessages),
        "openai-chat" => Some(&openai_chat::OpenAiChat),
        "open-responses" => Some(&open_responses::OpenResponses),
        "openai-responses" => Some(&open_responses::OpenAiResponses),
        "gemini" => Some(&gemini::Gemini),
        _ => None,
    }
}
