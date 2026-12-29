//! The settings every provider takes, read from the object a config file or a caller gives.
//!
//! A key is never read here: the environment is passed in as a function and read only when a
//! request is about to be sent, through [`crate::providers::route::Route::auth`].

use serde_json::Value;

use crate::error::{AiError, ErrorKind};
use crate::http::secret::Secret;
use crate::types::JsonObject;

/// Reads one environment variable; `None` when it is not set.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Keys that connect a provider. Every other key is a provider option.
const CONNECTION_KEYS: [&str; 6] = ["apiKey", "authToken", "baseURL", "headers", "body", "native"];

/// How the caller gave the API key.
#[derive(Debug, Clone, Default)]
pub enum ApiKeySetting {
    /// Not given: the key comes from the environment.
    #[default]
    Unset,
    /// `false`: no credential is sent, for a keyless host.
    Disabled,
    /// A key given directly. An empty key reads the environment, as no key does.
    Key(Secret),
}

/// The connection settings and provider options of one provider call.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub api_key: ApiKeySetting,
    /// A bearer token that replaces the key, for providers that take one.
    pub auth_token: Option<Secret>,
    pub base_url: Option<String>,
    /// Headers sent on every request; they do not replace the credential.
    pub headers: JsonObject,
    /// Fields merged into every request body.
    pub body: JsonObject,
    /// Provider options: the `native` object, earlier `providerOptions`, and any other setting.
    pub native: JsonObject,
}

impl Settings {
    /// Reads settings from a config object. Keys that connect the provider are taken out;
    /// every other key is a provider option, as the TypeScript package does.
    pub fn from_object(object: &JsonObject) -> Result<Self, AiError> {
        let mut native: JsonObject = object
            .iter()
            .filter(|(key, _)| {
                !CONNECTION_KEYS.contains(&key.as_str()) && key.as_str() != "providerOptions"
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for name in ["providerOptions", "native"] {
            if let Some(options) = object.get(name).and_then(Value::as_object) {
                native.extend(options.iter().map(|(key, value)| (key.clone(), value.clone())));
            }
        }
        Ok(Self {
            api_key: api_key(object.get("apiKey"))?,
            auth_token: auth_token(object.get("authToken"))?,
            base_url: object.get("baseURL").and_then(Value::as_str).map(str::to_owned),
            headers: object_of(object.get("headers")),
            body: object_of(object.get("body")),
            native,
        })
    }

    /// The request options these settings add over a model's presets: headers, body and native.
    pub fn request_options(&self) -> Option<Value> {
        let mut http = JsonObject::new();
        if !self.headers.is_empty() {
            http.insert("headers".to_owned(), Value::Object(self.headers.clone()));
        }
        if !self.body.is_empty() {
            http.insert("body".to_owned(), Value::Object(self.body.clone()));
        }
        let mut options = JsonObject::new();
        if !http.is_empty() {
            options.insert("http".to_owned(), Value::Object(http));
        }
        if !self.native.is_empty() {
            options.insert("native".to_owned(), Value::Object(self.native.clone()));
        }
        (!options.is_empty()).then_some(Value::Object(options))
    }
}

fn api_key(value: Option<&Value>) -> Result<ApiKeySetting, AiError> {
    match value {
        None | Some(Value::Null) => Ok(ApiKeySetting::Unset),
        Some(Value::Bool(false)) => Ok(ApiKeySetting::Disabled),
        Some(Value::String(key)) => Ok(ApiKeySetting::Key(Secret::new(key.clone()))),
        Some(_) => Err(AiError::new(ErrorKind::InvalidRequest, "apiKey must be a string or false")),
    }
}

fn auth_token(value: Option<&Value>) -> Result<Option<Secret>, AiError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(token)) => Ok(Some(Secret::new(token.clone()))),
        Some(_) => {
            Err(AiError::new(ErrorKind::ProviderConfiguration, "authToken must be a string"))
        }
    }
}

fn object_of(value: Option<&Value>) -> JsonObject {
    value.and_then(Value::as_object).cloned().unwrap_or_default()
}

/// Settings of a host that serves a provider's API at a base URL it is given, such as an
/// OpenAI-compatible or Anthropic-compatible host. Its `provider` string names the host.
#[derive(Debug, Clone, Default)]
pub struct HostedSettings {
    pub connection: Settings,
    pub provider: Option<String>,
}

impl HostedSettings {
    /// Reads the settings; a string `provider` is the host's name and is not a provider option.
    pub fn from_object(object: &JsonObject) -> Result<Self, AiError> {
        let provider = object.get("provider").and_then(Value::as_str).map(str::to_owned);
        let rest: JsonObject = if provider.is_some() {
            object
                .iter()
                .filter(|(key, _)| key.as_str() != "provider")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        } else {
            object.clone()
        };
        Ok(Self { connection: Settings::from_object(&rest)?, provider })
    }
}

/// A model's definition: what the caller says about one model, so it can be built without the
/// bundled catalog. Each part is optional and replaces the catalog's value.
#[derive(Debug, Clone, Default)]
pub struct Definition {
    pub api: Option<String>,
    pub capabilities: Option<Value>,
    pub compatibility: Option<Value>,
    pub limits: Option<Value>,
}

impl Definition {
    /// A definition from a catalog entry, on the API that the entry is listed under.
    pub fn from_entry(api: &str, entry: &Value) -> Self {
        Self {
            api: Some(api.to_owned()),
            capabilities: entry.get("capabilities").cloned(),
            compatibility: entry.get("compatibility").cloned(),
            limits: entry.get("limits").cloned(),
        }
    }

    /// A definition from a config object, as the caller writes one.
    pub fn from_object(object: &JsonObject) -> Self {
        Self {
            api: object.get("api").and_then(Value::as_str).map(str::to_owned),
            capabilities: object.get("capabilities").cloned(),
            compatibility: object.get("compatibility").cloned(),
            limits: object.get("limits").cloned(),
        }
    }
}
