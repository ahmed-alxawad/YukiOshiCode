//! Builds a provider's models: the model JSON the TypeScript package builds for the same settings,
//! and the credential that is read when a request is sent.

use serde_json::{Map, Value};

use super::settings::{ApiKeySetting, Definition, Env, Settings};
use crate::error::{AiError, ErrorKind};
use crate::http::client::Auth;
use crate::http::secret::Secret;
use crate::shared::merge_json;
use crate::types::{JsonObject, Model};

/// The request options an API applies under each request for one model.
pub type PresetOptions = fn(model_id: &str, capabilities: Option<&Value>) -> Option<Value>;

/// One API a provider serves: the protocol it speaks, its path and its presets.
#[derive(Clone)]
pub struct Api {
    pub name: &'static str,
    pub protocol: &'static str,
    /// The path under the base URL. `{model}` is replaced with the model ID.
    pub path: &'static str,
    pub capabilities: Option<Value>,
    pub options: Option<PresetOptions>,
}

/// What a provider is: its identity, its default host and how it takes a key.
#[derive(Debug, Clone)]
pub struct Spec {
    pub id: String,
    /// How configuration errors name the provider.
    pub name: &'static str,
    pub base_url: Option<&'static str>,
    /// Whether the settings must give a base URL; a default host is never assumed for it.
    pub require_base_url: bool,
    /// Environment variables read for the key, in order; the first set one wins.
    pub env: &'static [&'static str],
    pub header: &'static str,
    pub prefix: &'static str,
    /// Whether a bearer `authToken` setting replaces the key.
    pub auth_token: bool,
}

/// A provider with its APIs, its bundled catalog and its settings.
pub struct Provider {
    spec: Spec,
    apis: Vec<Api>,
    catalog: Option<Value>,
    query: JsonObject,
    settings: Settings,
}

impl Provider {
    pub fn new(spec: Spec, apis: Vec<Api>, catalog: Option<Value>, settings: Settings) -> Self {
        Self { spec, apis, catalog, query: JsonObject::new(), settings }
    }

    /// Query parameters every request of this provider carries.
    pub fn with_query(mut self, query: JsonObject) -> Self {
        self.query = query;
        self
    }

    /// A model as the bundled catalog defines it, on the API it recommends; any other ID is
    /// built on the first API.
    pub fn model(&self, model_id: &str) -> Result<Route, AiError> {
        self.build(model_id, self.bundled(model_id).as_ref())
    }

    /// A model as `definition` defines it. The bundled catalog is not read.
    pub fn model_as(&self, model_id: &str, definition: &Definition) -> Result<Route, AiError> {
        self.build(model_id, Some(definition))
    }

    fn bundled(&self, model_id: &str) -> Option<Definition> {
        let catalog = self.catalog.as_ref()?;
        self.apis.iter().find_map(|api| {
            let entry = catalog.get(api.name)?.get(model_id)?;
            Some(Definition::from_entry(api.name, entry))
        })
    }

    /// The catalog's capabilities for the model, from the first API that lists it.
    fn catalog_capabilities(&self, model_id: &str) -> Option<Value> {
        let catalog = self.catalog.as_ref()?;
        let entry = self.apis.iter().find_map(|api| catalog.get(api.name)?.get(model_id))?;
        entry.get("capabilities").cloned()
    }

    fn select(&self, definition: Option<&Definition>) -> Result<&Api, AiError> {
        let Some(name) = definition.and_then(|d| d.api.as_deref()) else {
            return self.apis.first().ok_or_else(|| self.unsupported("language", None));
        };
        self.apis
            .iter()
            .find(|api| api.name == name)
            .ok_or_else(|| self.unsupported("language", Some(name)))
    }

    fn unsupported(&self, kind: &str, name: Option<&str>) -> AiError {
        let named = name.map(|name| format!(" named {name}")).unwrap_or_default();
        AiError::new(
            ErrorKind::Unsupported,
            format!("{} serves no {kind} API{named}", self.spec.name),
        )
    }

    fn config_error(&self, message: &str) -> AiError {
        AiError::new(ErrorKind::ProviderConfiguration, format!("{} {message}", self.spec.name))
    }

    fn build(&self, model_id: &str, definition: Option<&Definition>) -> Result<Route, AiError> {
        let api = self.select(definition)?;
        let base_url = self.base_url()?;
        let token = self.token();
        let options = self.options(api, model_id);
        let capabilities = merge_capabilities(&[
            api.capabilities.as_ref(),
            definition.and_then(|d| d.capabilities.as_ref()),
        ]);
        let mut json = Map::new();
        json.insert("id".to_owned(), Value::String(model_id.to_owned()));
        json.insert("provider".to_owned(), Value::String(self.spec.id.clone()));
        json.insert("api".to_owned(), Value::String(api.name.to_owned()));
        json.insert("metadataKey".to_owned(), Value::String(self.spec.id.clone()));
        json.insert("protocol".to_owned(), Value::String(api.protocol.to_owned()));
        json.insert("path".to_owned(), Value::String(api.path.replace("{model}", model_id)));
        if let Some(base_url) = base_url {
            json.insert("baseURL".to_owned(), Value::String(base_url));
        }
        if !self.query.is_empty() {
            json.insert("query".to_owned(), Value::Object(self.query.clone()));
        }
        insert_some(&mut json, "options", options);
        insert_some(&mut json, "capabilities", capabilities);
        if let Some(definition) = definition {
            insert_some(&mut json, "compatibility", definition.compatibility.clone());
            insert_some(&mut json, "limits", definition.limits.clone());
        }
        let credential = Credential {
            token: token.cloned(),
            key: self.settings.api_key.clone(),
            header: self.spec.header,
            prefix: self.spec.prefix,
            env: self.spec.env,
        };
        Ok(Route { json: Value::Object(json), credential })
    }

    /// The bearer token setting, when this provider takes one. Setting a key with a token is an error.
    fn token(&self) -> Option<&Secret> {
        if !self.spec.auth_token {
            return None;
        }
        self.settings.auth_token.as_ref()
    }

    /// The host the model calls. A host the settings must name is never defaulted.
    fn base_url(&self) -> Result<Option<String>, AiError> {
        if self.token().is_some() && !matches!(self.settings.api_key, ApiKeySetting::Unset) {
            return Err(self.config_error("apiKey cannot be combined with authToken"));
        }
        if self.spec.require_base_url {
            return match self.settings.base_url.as_deref() {
                Some(url) if !url.is_empty() => Ok(Some(url.to_owned())),
                _ => Err(self.config_error("providers require a baseURL")),
            };
        }
        Ok(self.settings.base_url.clone().or_else(|| self.spec.base_url.map(str::to_owned)))
    }

    /// The API's presets under the settings' request options.
    fn options(&self, api: &Api, model_id: &str) -> Option<Value> {
        let presets = api
            .options
            .and_then(|preset| preset(model_id, self.catalog_capabilities(model_id).as_ref()));
        let mut merged = Value::Object(JsonObject::new());
        for layer in [presets, self.settings.request_options()].into_iter().flatten() {
            merge_json(&mut merged, layer);
        }
        merged.as_object().is_some_and(|object| !object.is_empty()).then_some(merged)
    }
}

fn insert_some(json: &mut JsonObject, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        json.insert(key.to_owned(), value);
    }
}

/// Layers of capabilities: each layer's keys replace the earlier ones, and two objects under the
/// same key are merged one level deep, as the TypeScript package does.
pub fn merge_capabilities(layers: &[Option<&Value>]) -> Option<Value> {
    let mut merged: Option<JsonObject> = None;
    for layer in layers.iter().flatten().filter_map(|value| value.as_object()) {
        let target = merged.get_or_insert_with(JsonObject::new);
        for (key, after) in layer {
            let combined = match (target.get(key).and_then(Value::as_object), after.as_object()) {
                (Some(before), Some(after)) => {
                    let mut both = before.clone();
                    both.extend(after.iter().map(|(k, v)| (k.clone(), v.clone())));
                    Value::Object(both)
                }
                _ => after.clone(),
            };
            target.insert(key.clone(), combined);
        }
    }
    merged.map(Value::Object)
}

/// A model's request-time credential: the key or token it sends, and where it finds one.
#[derive(Debug, Clone)]
struct Credential {
    token: Option<Secret>,
    key: ApiKeySetting,
    header: &'static str,
    prefix: &'static str,
    env: &'static [&'static str],
}

impl Credential {
    fn resolve(&self, env: Env<'_>) -> Result<Auth, AiError> {
        if let Some(token) = &self.token {
            return Ok(Auth::bearer(token.clone()));
        }
        match &self.key {
            ApiKeySetting::Disabled => Ok(Auth::None),
            ApiKeySetting::Key(key) if !key.is_empty() => Ok(self.custom(key.clone())),
            _ => self.read_env(env),
        }
    }

    fn read_env(&self, env: Env<'_>) -> Result<Auth, AiError> {
        let Some(last) = self.env.last() else {
            return Err(AiError::new(ErrorKind::Authentication, "Missing auth credential: apiKey"));
        };
        for name in self.env {
            if let Some(value) = env(name).filter(|value| !value.is_empty()) {
                return Ok(self.custom(Secret::new(value)));
            }
        }
        Err(AiError::new(ErrorKind::Authentication, format!("{last} is not set")))
    }

    fn custom(&self, key: Secret) -> Auth {
        Auth::custom(self.header, self.prefix, key)
    }
}

/// A model ready to send: its JSON in the TypeScript shape and the credential it sends.
#[derive(Debug, Clone)]
pub struct Route {
    json: Value,
    credential: Credential,
}

impl Route {
    /// The model as the TypeScript package's JSON shape gives it.
    pub fn json(&self) -> &Value {
        &self.json
    }

    /// The model as the protocols take it.
    pub fn model(&self) -> Result<Model, AiError> {
        serde_json::from_value(self.json.clone())
            .map_err(|error| AiError::invalid_request(format!("model does not load: {error}")))
    }

    /// The credential a request sends, read now from `env`. Fails when a key is required and none is set.
    pub fn auth(&self, env: Env<'_>) -> Result<Auth, AiError> {
        self.credential.resolve(env)
    }
}
