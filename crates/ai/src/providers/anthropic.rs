//! Anthropic and Anthropic-compatible hosts: the Messages API, keyed by `x-api-key` or a bearer token.

use serde_json::{Value, json};

use super::route::{Api, Provider, Spec};
use super::settings::{HostedSettings, Settings};

pub const BASE_URL: &str = "https://api.anthropic.com/v1";
const CATALOG: &str = include_str!("catalog/anthropic.json");

/// Anthropic's own API, at its default host unless the settings name another.
pub fn anthropic(settings: Settings) -> Provider {
    let spec = Spec {
        id: "anthropic".to_owned(),
        name: "Anthropic",
        base_url: Some(BASE_URL),
        require_base_url: false,
        env: &["ANTHROPIC_API_KEY"],
        header: "x-api-key",
        prefix: "",
        auth_token: true,
    };
    Provider::new(spec, vec![messages_api()], catalog(), settings)
}

/// A host that serves the Messages API at the base URL the settings give.
pub fn anthropic_compatible(hosted: HostedSettings) -> Provider {
    let spec = Spec {
        id: hosted.provider.unwrap_or_else(|| "anthropic-compatible".to_owned()),
        name: "Anthropic-compatible",
        base_url: None,
        require_base_url: true,
        env: &[],
        header: "x-api-key",
        prefix: "",
        auth_token: true,
    };
    Provider::new(spec, vec![messages_api()], None, hosted.connection)
}

fn messages_api() -> Api {
    Api {
        name: "messages",
        protocol: "anthropic-messages",
        path: "/messages",
        capabilities: Some(json!({ "cache": { "explicit": true } })),
        options: None,
    }
}

fn catalog() -> Option<Value> {
    serde_json::from_str(CATALOG).ok()
}
