//! Google's Gemini API, keyed by `x-goog-api-key`. The first of three environment variables that is set is the key.

use super::route::{Api, Provider, Spec};
use super::settings::Settings;

pub const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

pub fn google(settings: Settings) -> Provider {
    let spec = Spec {
        id: "google".to_owned(),
        name: "google",
        base_url: Some(BASE_URL),
        require_base_url: false,
        env: &["GOOGLE_GENERATIVE_AI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
        header: "x-goog-api-key",
        prefix: "",
        auth_token: false,
    };
    let api = Api {
        name: "generate-content",
        protocol: "gemini",
        path: "/models/{model}:streamGenerateContent?alt=sse",
        capabilities: None,
        options: None,
    };
    Provider::new(spec, vec![api], None, settings)
}
