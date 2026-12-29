//! The `anthropic-version` and `anthropic-beta` headers. The beta flags a request needs are
//! merged with the ones the caller already sent.

use crate::types::{Message, Part, Request, Role};

use super::messages;
use super::model;
use super::options::{self, Options};

const VERSION: &str = "2023-06-01";
const INTERLEAVED_THINKING: &str = "interleaved-thinking-2025-05-14";
const COMPACTION: &str = "compact-2026-01-12";
const OUTPUT_CONFIG: &str = "mid-conversation-output-config-2026-07-01";
const INLINE_TOOLS: &str = "inline-tools-2026-09-15";
const FAST_MODE: &str = "fast-mode-2026-02-01";
const THINKING_BINDING: &str = "thinking-binding-controls-2026-08-01";
const THINKING_TITLES: &str = "thinking-display-titles-2026-12-01";

pub fn headers(request: &Request) -> Vec<(String, String)> {
    let options = options::parse(request.native.as_ref()).unwrap_or_default();
    let mut betas = existing_betas(request);
    for beta in required_betas(request, &options) {
        if !betas.iter().any(|known| known == beta) {
            betas.push(beta.to_owned());
        }
    }
    vec![
        ("anthropic-version".to_owned(), VERSION.to_owned()),
        ("anthropic-beta".to_owned(), betas.join(",")),
    ]
}

/// The `anthropic-beta` values the caller already sent, in their order.
fn existing_betas(request: &Request) -> Vec<String> {
    let headers = request.http.as_ref().and_then(|http| http.headers.as_ref());
    let value = headers.and_then(|headers| {
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
            .and_then(|(_, value)| value.as_str())
    });
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|beta| !beta.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The flags this request's body needs, in the order the API documents them.
fn required_betas(request: &Request, options: &Options) -> Vec<&'static str> {
    let plan = messages::plan(request, options.effort.clone());
    let mut betas = vec![INTERLEAVED_THINKING];
    if sends_compaction(options, &plan.messages) {
        betas.push(COMPACTION);
    }
    if plan.messages.iter().any(|message| messages::effort_marker(message).is_some()) {
        betas.push(OUTPUT_CONFIG);
    }
    if plan.messages.iter().any(|message| changes_tools(message)) {
        betas.push(INLINE_TOOLS);
    }
    if options.passthrough.contains_key("speed") {
        betas.push(FAST_MODE);
    }
    betas.extend(thinking_betas(request, options));
    betas
}

/// Compaction is requested by the caller, or replayed from an earlier turn.
fn sends_compaction(options: &Options, planned: &[&Message]) -> bool {
    let requested = options
        .context_management
        .as_ref()
        .and_then(|management| management.get("edits"))
        .and_then(|edits| edits.as_array())
        .is_some_and(|edits| !edits.is_empty());
    let replayed = planned
        .iter()
        .flat_map(|message| &message.content)
        .any(|part| matches!(part, Part::Compaction { .. }));
    requested || replayed
}

fn changes_tools(message: &Message) -> bool {
    message.role == Role::System
        && message
            .tools
            .as_ref()
            .is_some_and(|changes| !changes.add.is_empty() || !changes.remove.is_empty())
}

fn thinking_betas(request: &Request, options: &Options) -> Vec<&'static str> {
    let thinking = options.thinking.as_ref();
    if model::thinking_is_off(thinking) {
        return Vec::new();
    }
    let mut betas = Vec::new();
    let caller_binds = thinking.is_some_and(|t| t.get("block_binding").is_some());
    if caller_binds || model::supports_thinking_binding(&request.model) {
        betas.push(THINKING_BINDING);
    }
    let titles = thinking.and_then(|t| t.get("display")).and_then(|d| d.as_str()) == Some("titles");
    if titles {
        betas.push(THINKING_TITLES);
    }
    betas
}
