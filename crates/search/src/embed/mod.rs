//! Embedding providers: each turns texts into vectors with one HTTP call.
//!
//! Models, endpoints, headers, request bodies, timeouts and the checks on replies follow the TypeScript
//! package. Bedrock signs its requests with SigV4 and reads its sign-in data as `aws_credentials` describes.

pub mod aws_credentials;
pub mod bedrock;
pub mod http;
pub mod retry;

use std::time::Duration;

use reqwest::Url;
use reqwest::blocking::Client;
use serde_json::{Value, json};

use std::sync::Arc;

use crate::error::{Error, Result};
use crate::net::new_client;
use crate::types::ProviderName;
use aws_credentials::SystemEnvironment;
use bedrock::{BedrockEmbedder, BedrockOptions};
use http::{bearer_headers, check_vectors, open_ai_vectors, post_json};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// Local models can be slow to load on first use.
const OLLAMA_TIMEOUT: Duration = Duration::from_secs(120);
const OLLAMA_DEFAULT_URL: &str = "http://localhost:11434";

/// The settings a provider reads from the configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbedderConfig {
    pub provider: ProviderName,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    /// Pins the upstream host of OpenRouter; fallbacks are then switched off.
    pub specific_provider: Option<String>,
    /// Bedrock only: the region, else the environment or the profile decides.
    pub region: Option<String>,
    /// Bedrock only: the shared profile to read keys from.
    pub profile: Option<String>,
}

/// Some providers embed stored code and search queries differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedPurpose {
    Document,
    Query,
}

/// Options for creating an embedder. The fixed endpoints of the hosted providers can be moved to another origin,
/// so the tests can point them at a local server.
#[derive(Debug, Clone, Default)]
pub struct EmbedderOptions {
    pub fixed_origin: Option<String>,
}

pub trait Embedder {
    fn model(&self) -> &str;
    /// One vector per text, in the same order. Empty input makes no request.
    fn embed(&self, texts: &[String], purpose: EmbedPurpose) -> Result<Vec<Vec<f64>>>;
}

/// The request shape of one provider: where it posts, how, and how the reply is read.
struct Spec {
    label: String,
    url: String,
    headers: Vec<(String, String)>,
    timeout: Duration,
    model: String,
    body: BodyStyle,
    reply: ReplyStyle,
}

#[derive(Clone, Copy)]
enum BodyStyle {
    /// `{ model, input }`.
    Plain,
    /// Voyage: `input_type` is "query" for search and "document" for indexing.
    Voyage,
    /// OpenRouter: optionally pins the upstream provider.
    OpenRouter,
}

#[derive(Clone, Copy)]
enum ReplyStyle {
    OpenAi,
    Ollama,
}

struct HttpEmbedder {
    client: Client,
    spec: Spec,
    pin: Option<String>,
}

impl Embedder for HttpEmbedder {
    fn model(&self) -> &str {
        &self.spec.model
    }

    fn embed(&self, texts: &[String], purpose: EmbedPurpose) -> Result<Vec<Vec<f64>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = self.build_body(texts, purpose);
        let reply = post_json(
            &self.client,
            &self.spec.label,
            &self.spec.url,
            &self.spec.headers,
            &body,
            self.spec.timeout,
        )?;
        match self.spec.reply {
            ReplyStyle::OpenAi => open_ai_vectors(&self.spec.label, &reply, texts.len()),
            ReplyStyle::Ollama => {
                check_vectors(&self.spec.label, reply.get("embeddings"), texts.len())
            }
        }
    }
}

impl HttpEmbedder {
    fn build_body(&self, texts: &[String], purpose: EmbedPurpose) -> Value {
        let model = &self.spec.model;
        match self.spec.body {
            BodyStyle::Plain => json!({ "model": model, "input": texts }),
            BodyStyle::Voyage => json!({
                "model": model,
                "input": texts,
                "input_type": if purpose == EmbedPurpose::Query { "query" } else { "document" },
            }),
            BodyStyle::OpenRouter => match &self.pin {
                Some(pin) => json!({
                    "model": model,
                    "input": texts,
                    "provider": { "order": [pin], "allow_fallbacks": false },
                }),
                None => json!({ "model": model, "input": texts }),
            },
        }
    }
}

/// Creates the embedder for a configuration. Missing settings are reported here, before any request.
pub fn create_embedder(
    config: &EmbedderConfig,
    options: &EmbedderOptions,
) -> Result<Box<dyn Embedder + Send + Sync>> {
    let provider = config.provider;
    let model = resolve_model(config, provider)?;
    if provider == ProviderName::Bedrock {
        let embedder = BedrockEmbedder::new(
            BedrockOptions {
                model,
                region: config.region.clone(),
                profile: config.profile.clone(),
                fixed_origin: options.fixed_origin.clone(),
            },
            Arc::new(SystemEnvironment),
        )?;
        return Ok(Box::new(embedder));
    }
    let spec = match provider {
        ProviderName::Ollama => ollama_spec(config, model)?,
        ProviderName::OpenaiCompatible => openai_compatible_spec(config, model)?,
        ProviderName::Voyage => fixed_spec(provider, config, model, options, BodyStyle::Voyage)?,
        ProviderName::Openrouter => {
            fixed_spec(provider, config, model, options, BodyStyle::OpenRouter)?
        }
        other => fixed_spec(other, config, model, options, BodyStyle::Plain)?,
    };
    let pin =
        if provider == ProviderName::Openrouter { config.specific_provider.clone() } else { None };
    let client = new_client(DEFAULT_TIMEOUT).map_err(|source| Error::EmbedSend {
        label: spec.label.clone(),
        source: source.without_url(),
    })?;
    Ok(Box::new(HttpEmbedder { client, spec, pin }))
}

/// The default models, as in the TypeScript spec table. A model set in the configuration always wins.
fn default_model(provider: ProviderName) -> Option<&'static str> {
    Some(match provider {
        ProviderName::Openai => "text-embedding-3-small",
        ProviderName::Ollama => "nomic-embed-text",
        ProviderName::Gemini => "gemini-embedding-001",
        ProviderName::Bedrock => "amazon.titan-embed-text-v2:0",
        ProviderName::Mistral => "codestral-embed-2505",
        ProviderName::Voyage => "voyage-code-3",
        ProviderName::Openrouter => "openai/text-embedding-3-small",
        ProviderName::VercelAiGateway => "text-embedding-3-small",
        ProviderName::OpenaiCompatible => return None,
    })
}

/// The fixed endpoint of a hosted provider, or `None` for the ones whose URL the person sets.
fn fixed_endpoint(provider: ProviderName) -> Option<&'static str> {
    Some(match provider {
        ProviderName::Openai => "https://api.openai.com/v1/embeddings",
        ProviderName::Gemini => {
            "https://generativelanguage.googleapis.com/v1beta/openai/embeddings"
        }
        ProviderName::Mistral => "https://api.mistral.ai/v1/embeddings",
        ProviderName::VercelAiGateway => "https://ai-gateway.vercel.sh/v1/embeddings",
        ProviderName::Openrouter => "https://openrouter.ai/api/v1/embeddings",
        ProviderName::Voyage => "https://api.voyageai.com/v1/embeddings",
        ProviderName::Ollama | ProviderName::OpenaiCompatible | ProviderName::Bedrock => {
            return None;
        }
    })
}

/// Providers that cannot work without a key.
fn key_required(provider: ProviderName) -> bool {
    matches!(
        provider,
        ProviderName::Openai
            | ProviderName::Gemini
            | ProviderName::Mistral
            | ProviderName::VercelAiGateway
            | ProviderName::Openrouter
            | ProviderName::Voyage
    )
}

fn resolve_model(config: &EmbedderConfig, provider: ProviderName) -> Result<String> {
    config
        .model
        .clone()
        .filter(|model| !model.is_empty())
        .or_else(|| default_model(provider).map(str::to_string))
        .ok_or_else(|| Error::MissingModel(provider.as_str().to_string()))
}

fn required(value: Option<&String>, key: &str) -> Result<String> {
    match value {
        Some(text) if !text.is_empty() => Ok(text.clone()),
        _ => Err(Error::MissingSetting(key.to_string())),
    }
}

fn fixed_spec(
    provider: ProviderName,
    config: &EmbedderConfig,
    model: String,
    options: &EmbedderOptions,
    body: BodyStyle,
) -> Result<Spec> {
    let endpoint =
        fixed_endpoint(provider).ok_or_else(|| Error::NoEndpoint(provider.as_str().to_string()))?;
    if key_required(provider) {
        required(config.api_key.as_ref(), &format!("{}.apiKey", provider.as_str()))?;
    }
    Ok(Spec {
        label: provider.as_str().to_string(),
        url: move_origin(endpoint, options.fixed_origin.as_deref()),
        headers: bearer_headers(config.api_key.as_deref()),
        timeout: DEFAULT_TIMEOUT,
        model,
        body,
        reply: ReplyStyle::OpenAi,
    })
}

/// Replaces the scheme and host of a fixed endpoint with another origin, keeping the path.
fn move_origin(endpoint: &str, origin: Option<&str>) -> String {
    let Some(origin) = origin else { return endpoint.to_string() };
    let path_start = endpoint
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| endpoint.len() - rest.len() + i));
    match path_start {
        Some(start) => format!("{}{}", origin.trim_end_matches('/'), &endpoint[start..]),
        None => endpoint.to_string(),
    }
}

fn openai_compatible_spec(config: &EmbedderConfig, model: String) -> Result<Spec> {
    let base_url = required(config.base_url.as_ref(), "openai-compatible.baseUrl")?;
    Ok(Spec {
        label: "openai-compatible".to_string(),
        url: resolve_compatible_url(&base_url)?,
        headers: compatible_headers(config.api_key.as_deref()),
        timeout: DEFAULT_TIMEOUT,
        model,
        body: BodyStyle::Plain,
        reply: ReplyStyle::OpenAi,
    })
}

/// Azure reads `api-key`, other servers read the bearer token, so both are sent.
fn compatible_headers(api_key: Option<&str>) -> Vec<(String, String)> {
    match api_key.filter(|key| !key.is_empty()) {
        Some(key) => {
            let mut headers = bearer_headers(Some(key));
            headers.push(("api-key".to_string(), key.to_string()));
            headers
        }
        None => Vec::new(),
    }
}

/// Accepts a base URL (appends /embeddings) or a full endpoint such as an Azure deployment or a Databricks serving URL.
pub fn resolve_compatible_url(base_url: &str) -> Result<String> {
    let mut url = Url::parse(base_url).map_err(|_| Error::InvalidBaseUrl)?;
    let path = url.path().trim_end_matches('/').to_string();
    if path_is_endpoint(&path) {
        return Ok(url.to_string());
    }
    url.set_path(&format!("{path}/embeddings"));
    Ok(url.to_string())
}

fn path_is_endpoint(path: &str) -> bool {
    ["/embeddings", "/embed", "/invocations"].iter().any(|suffix| path.ends_with(suffix))
}

fn ollama_spec(config: &EmbedderConfig, model: String) -> Result<Spec> {
    let base = config.base_url.as_deref().unwrap_or(OLLAMA_DEFAULT_URL).trim_end_matches('/');
    Ok(Spec {
        label: "ollama".to_string(),
        url: format!("{base}/api/embed"),
        headers: Vec::new(),
        timeout: OLLAMA_TIMEOUT,
        model,
        body: BodyStyle::Plain,
        reply: ReplyStyle::Ollama,
    })
}
