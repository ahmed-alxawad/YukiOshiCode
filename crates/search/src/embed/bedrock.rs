//! The Bedrock embedder: the Titan and Cohere embedding models, called with SigV4 signed requests.
//!
//! Requests, bodies, reply checks and error texts follow the TypeScript package, which calls Bedrock through the
//! AWS SDK. Signing is the `yukioshi-ai` crate's SigV4 module; the sign-in data comes from `aws_credentials`.

use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use yukioshi_ai::http::sigv4::{SigningRequest, sign_now};

use super::aws_credentials::{Environment, resolve_credentials, resolve_region};
use super::{EmbedPurpose, Embedder};
use crate::error::{Error, Result};
use crate::net::new_client;
use crate::store::qdrant::encode_uri_component;

const LABEL: &str = "bedrock";
const SERVICE: &str = "bedrock";
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// Titan takes one text per request.
    Titan,
    /// Cohere takes a list of texts and an input type.
    Cohere,
}

pub struct BedrockOptions {
    pub model: String,
    pub region: Option<String>,
    pub profile: Option<String>,
    /// Moves the endpoint to another origin, so the tests can point it at a local server.
    pub fixed_origin: Option<String>,
}

pub struct BedrockEmbedder {
    client: Client,
    model: String,
    family: Family,
    region: String,
    profile: String,
    origin: String,
    environment: Arc<dyn Environment + Send + Sync>,
}

impl BedrockEmbedder {
    pub fn new(
        options: BedrockOptions,
        environment: Arc<dyn Environment + Send + Sync>,
    ) -> Result<Self> {
        let family = family_of(&options.model)?;
        let profile =
            super::aws_credentials::profile_name(options.profile.as_deref(), environment.as_ref());
        let region = resolve_region(options.region.as_deref(), &profile, environment.as_ref());
        let client = new_client(TIMEOUT).map_err(|source| Error::EmbedSend {
            label: LABEL.to_string(),
            source: source.without_url(),
        })?;
        let origin = match options.fixed_origin.as_deref() {
            Some(origin) => origin.trim_end_matches('/').to_string(),
            None => format!("https://bedrock-runtime.{region}.amazonaws.com"),
        };
        Ok(Self { client, model: options.model, family, region, profile, origin, environment })
    }

    fn invoke(&self, payload: &Value) -> Result<Value> {
        let body = payload.to_string();
        let url = self.invoke_url()?;
        let credentials =
            resolve_credentials(self.environment.as_ref(), &self.region, &self.profile)?;
        let headers = [
            ("content-type".to_string(), "application/json".to_string()),
            ("accept".to_string(), "application/json".to_string()),
        ];
        let request = SigningRequest {
            method: "POST",
            url: &url,
            headers: &headers,
            body: body.as_bytes(),
            service: SERVICE,
        };
        let signed = sign_now(&credentials, &request)
            .map_err(|source| Error::AwsSigning(source.to_string()))?;
        let mut builder = self.client.post(url.clone()).timeout(TIMEOUT).body(body);
        for (name, value) in &signed {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let response = builder.send().map_err(|source| Error::EmbedSend {
            label: LABEL.to_string(),
            source: source.without_url(),
        })?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Error::EmbedStatus { label: LABEL.to_string(), status });
        }
        let text = response.text().map_err(|source| Error::EmbedSend {
            label: LABEL.to_string(),
            source: source.without_url(),
        })?;
        serde_json::from_str(&text)
            .map_err(|source| Error::EmbedBody { label: LABEL.to_string(), source })
    }

    /// The model id is one path segment; its colon is written as `%3A`, as the AWS SDK writes it.
    fn invoke_url(&self) -> Result<Url> {
        let model = encode_uri_component(&self.model);
        Url::parse(&format!("{}/model/{model}/invoke", self.origin))
            .map_err(|_| Error::NoEndpoint(LABEL.to_string()))
    }

    fn embed_titan(&self, texts: &[String]) -> Result<Vec<Vec<f64>>> {
        let mut vectors = Vec::with_capacity(texts.len());
        for text in texts {
            let body = self.invoke(&json!({ "inputText": text }))?;
            vectors.push(body.get("embedding").cloned().unwrap_or(Value::Null));
        }
        super::http::check_vectors(LABEL, Some(&Value::Array(vectors)), texts.len())
    }

    fn embed_cohere(&self, texts: &[String], purpose: EmbedPurpose) -> Result<Vec<Vec<f64>>> {
        let input_type =
            if purpose == EmbedPurpose::Query { "search_query" } else { "search_document" };
        let body = self.invoke(&json!({ "texts": texts, "input_type": input_type }))?;
        super::http::check_vectors(LABEL, body.get("embeddings"), texts.len())
    }
}

impl Embedder for BedrockEmbedder {
    fn model(&self) -> &str {
        &self.model
    }

    fn embed(&self, texts: &[String], purpose: EmbedPurpose) -> Result<Vec<Vec<f64>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        match self.family {
            Family::Titan => self.embed_titan(texts),
            Family::Cohere => self.embed_cohere(texts, purpose),
        }
    }
}

fn family_of(model: &str) -> Result<Family> {
    if model.starts_with("amazon.titan-embed") {
        Ok(Family::Titan)
    } else if model.starts_with("cohere.embed") {
        Ok(Family::Cohere)
    } else {
        Err(Error::UnsupportedBedrockModel(model.to_string()))
    }
}
