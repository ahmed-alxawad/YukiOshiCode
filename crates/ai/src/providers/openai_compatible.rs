//! Hosts that serve the OpenAI API at a base URL the settings give, such as local servers and gateways.

use super::openai::stateless_options;
use super::route::{Api, Provider, Spec};
use super::settings::HostedSettings;

/// A host that serves the OpenAI API. The host's `provider` name is the provider ID it reports.
pub fn openai_compatible(hosted: HostedSettings) -> Provider {
    let spec = Spec {
        id: hosted.provider.unwrap_or_else(|| "openai-compatible".to_owned()),
        name: "OpenAI-compatible",
        base_url: None,
        require_base_url: true,
        env: &[],
        header: "authorization",
        prefix: "Bearer ",
        auth_token: false,
    };
    let apis = vec![chat_api(), responses_api()];
    Provider::new(spec, apis, None, hosted.connection)
}

fn chat_api() -> Api {
    Api {
        name: "chat-completions",
        protocol: "openai-chat",
        path: "/chat/completions",
        capabilities: None,
        options: None,
    }
}

fn responses_api() -> Api {
    Api {
        name: "responses",
        protocol: "open-responses",
        path: "/responses",
        capabilities: None,
        options: Some(stateless_options),
    }
}
