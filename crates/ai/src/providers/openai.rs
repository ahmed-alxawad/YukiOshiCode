//! OpenAI's API: the Responses API by default, and Chat Completions too. Keyed by a bearer key.

use serde_json::{Value, json};

use super::route::{Api, Provider, Spec};
use super::settings::Settings;
use crate::error::AiError;
use crate::shared::merge_json;
use crate::types::JsonObject;

pub const BASE_URL: &str = "https://api.openai.com/v1";
const CATALOG: &str = include_str!("catalog/openai.json");
const ORGANIZATION_HEADER: &str = "OpenAI-Organization";
const PROJECT_HEADER: &str = "OpenAI-Project";

/// OpenAI's settings: the connection settings plus the organization, project and query parameters
/// that become headers and query on every request.
#[derive(Debug, Clone, Default)]
pub struct OpenAiSettings {
    pub connection: Settings,
    pub organization: Option<String>,
    pub project: Option<String>,
    pub query: JsonObject,
}

impl OpenAiSettings {
    /// Reads the settings from a config object. `organization` and `project` become headers,
    /// `queryParams` becomes the query; the caller's own headers win over them.
    pub fn from_object(object: &JsonObject) -> Result<Self, AiError> {
        let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_owned);
        let query =
            object.get("queryParams").and_then(Value::as_object).cloned().unwrap_or_default();
        let rest: JsonObject = object
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "organization" | "project" | "queryParams"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let mut connection = Settings::from_object(&rest)?;
        let mut headers = JsonObject::new();
        if let Some(organization) = text("organization") {
            headers.insert(ORGANIZATION_HEADER.to_owned(), Value::String(organization));
        }
        if let Some(project) = text("project") {
            headers.insert(PROJECT_HEADER.to_owned(), Value::String(project));
        }
        headers.extend(connection.headers);
        connection.headers = headers;
        Ok(Self { connection, organization: text("organization"), project: text("project"), query })
    }
}

/// OpenAI with its default host, unless the settings name another.
pub fn openai(settings: OpenAiSettings) -> Provider {
    let spec = Spec {
        id: "openai".to_owned(),
        name: "openai",
        base_url: Some(BASE_URL),
        require_base_url: false,
        env: &["OPENAI_API_KEY"],
        header: "authorization",
        prefix: "Bearer ",
        auth_token: false,
    };
    let apis = vec![responses_api(), chat_api()];
    Provider::new(spec, apis, catalog(), settings.connection).with_query(settings.query)
}

fn responses_api() -> Api {
    Api {
        name: "responses",
        protocol: "openai-responses",
        path: "/responses",
        capabilities: None,
        options: Some(responses_options),
    }
}

fn chat_api() -> Api {
    Api {
        name: "chat-completions",
        protocol: "openai-chat",
        path: "/chat/completions",
        capabilities: Some(json!({ "cache": { "affinity": true } })),
        options: Some(chat_options),
    }
}

/// The options of a stateless Responses host: nothing stored, reasoning carried forward encrypted.
pub fn stateless_options(_model_id: &str, _capabilities: Option<&Value>) -> Option<Value> {
    Some(json!({ "native": { "store": false, "include": ["reasoning.encrypted_content"] } }))
}

fn responses_options(model_id: &str, capabilities: Option<&Value>) -> Option<Value> {
    let mut options = stateless_options(model_id, capabilities)?;
    merge_json(&mut options, chat_options(model_id, capabilities)?);
    Some(options)
}

fn chat_options(model_id: &str, capabilities: Option<&Value>) -> Option<Value> {
    Some(json!({ "native": default_native(model_id, capabilities) }))
}

/// Options every OpenAI model gets: no storage, and medium reasoning effort for GPT-5 models that reason.
fn default_native(model_id: &str, capabilities: Option<&Value>) -> Value {
    let mut native = json!({ "store": false });
    if let Some(reasoning) = gpt5_native(model_id, capabilities) {
        merge_json(&mut native, reasoning);
    }
    native
}

fn gpt5_native(model_id: &str, capabilities: Option<&Value>) -> Option<Value> {
    let reasoning_off =
        capabilities.and_then(|c| c.pointer("/reasoning/supported")).and_then(Value::as_bool);
    if reasoning_off == Some(false) {
        return None;
    }
    let id = model_id.to_ascii_lowercase();
    if !id.contains("gpt-5") || id.contains("gpt-5-chat") || id.contains("gpt-5-pro") {
        return None;
    }
    Some(json!({ "reasoningEffort": "medium", "reasoningSummary": "auto" }))
}

fn catalog() -> Option<Value> {
    serde_json::from_str(CATALOG).ok()
}
