//! The indexing section of the user's configuration: parsing with strict keys and ranges, and the mapping onto
//! embedder options. Only the chosen provider's own section is read, so a key for another provider never leaks.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::scan::normalize_extensions;
use crate::types::ProviderName;

/// An API key. Its `Debug` output hides the value, so a log line cannot show it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// The vector store named in the settings. `lancedb` is the name of older files; it opens the local store now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VectorStoreKind {
    /// Kept so that files written with the old name still parse.
    Lancedb,
    Local,
    Qdrant,
}

/// Strict sections: an unknown key is an error, so a typo in the user's file is reported and not ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ApiKeySection {
    #[serde(default, deserialize_with = "required")]
    pub api_key: Option<Secret>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BaseUrlSection {
    #[serde(default, deserialize_with = "required")]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OpenAiCompatibleSection {
    #[serde(default, deserialize_with = "required")]
    pub base_url: Option<String>,
    #[serde(default, deserialize_with = "required")]
    pub api_key: Option<Secret>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BedrockSection {
    #[serde(default, deserialize_with = "required")]
    pub region: Option<String>,
    #[serde(default, deserialize_with = "required")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OpenRouterSection {
    #[serde(default, deserialize_with = "required")]
    pub api_key: Option<Secret>,
    #[serde(default, deserialize_with = "required")]
    pub specific_provider: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct QdrantSection {
    #[serde(default, deserialize_with = "required")]
    pub url: Option<String>,
    #[serde(default, deserialize_with = "required")]
    pub api_key: Option<Secret>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LanceDbSection {
    #[serde(default, deserialize_with = "required")]
    pub directory: Option<String>,
}

/// The `indexing` section. Every key is optional; an empty section is valid.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IndexingConfig {
    #[serde(default, deserialize_with = "required")]
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "required")]
    pub provider: Option<ProviderName>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "nullable_positive")]
    pub dimension: Option<u64>,
    #[serde(default, deserialize_with = "required")]
    pub vector_store: Option<VectorStoreKind>,
    #[serde(default, deserialize_with = "unit_interval")]
    pub search_min_score: Option<f64>,
    #[serde(default, deserialize_with = "positive_int")]
    pub search_max_results: Option<u64>,
    #[serde(default, deserialize_with = "positive_int")]
    pub embedding_batch_size: Option<u64>,
    #[serde(default, deserialize_with = "positive_int")]
    pub scanner_max_batch_retries: Option<u64>,
    #[serde(default, deserialize_with = "extension_list")]
    pub file_extensions: Option<Vec<String>>,
    #[serde(default, deserialize_with = "required")]
    pub openai: Option<ApiKeySection>,
    #[serde(default, deserialize_with = "required")]
    pub ollama: Option<BaseUrlSection>,
    #[serde(default, rename = "openai-compatible", deserialize_with = "required")]
    pub openai_compatible: Option<OpenAiCompatibleSection>,
    #[serde(default, deserialize_with = "required")]
    pub gemini: Option<ApiKeySection>,
    #[serde(default, deserialize_with = "required")]
    pub mistral: Option<ApiKeySection>,
    #[serde(default, rename = "vercel-ai-gateway", deserialize_with = "required")]
    pub vercel_ai_gateway: Option<ApiKeySection>,
    #[serde(default, deserialize_with = "required")]
    pub bedrock: Option<BedrockSection>,
    #[serde(default, deserialize_with = "required")]
    pub openrouter: Option<OpenRouterSection>,
    #[serde(default, deserialize_with = "required")]
    pub voyage: Option<ApiKeySection>,
    #[serde(default, deserialize_with = "required")]
    pub qdrant: Option<QdrantSection>,
    #[serde(default, deserialize_with = "required")]
    pub lancedb: Option<LanceDbSection>,
}

/// Accepts a value only when it is present and not null, as the zod `optional()` schemas do.
fn required<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn positive_int<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f64::deserialize(deserializer)?;
    if value.is_finite() && value.fract() == 0.0 && value >= 1.0 {
        Ok(Some(value as u64))
    } else {
        Err(serde::de::Error::custom("expected a positive integer"))
    }
}

fn nullable_positive<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<f64>::deserialize(deserializer)?;
    match value {
        None => Ok(None),
        Some(number) if number.is_finite() && number.fract() == 0.0 && number >= 1.0 => {
            Ok(Some(number as u64))
        }
        Some(_) => Err(serde::de::Error::custom("expected a positive integer or null")),
    }
}

fn unit_interval<'de, D>(deserializer: D) -> std::result::Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f64::deserialize(deserializer)?;
    if (0.0..=1.0).contains(&value) {
        Ok(Some(value))
    } else {
        Err(serde::de::Error::custom("expected a number from 0 to 1"))
    }
}

/// A non-empty list of extensions, normalised. A list that is empty after normalising is refused as well.
fn extension_list<'de, D>(deserializer: D) -> std::result::Result<Option<Vec<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    let list = Vec::<String>::deserialize(deserializer)?;
    if list.is_empty() {
        return Err(serde::de::Error::custom("expected at least one file extension"));
    }
    let normalized = normalize_extensions(&list);
    if normalized.is_empty() {
        return Err(serde::de::Error::custom("fileExtensions must contain at least one extension"));
    }
    Ok(Some(normalized))
}

/// The embedder and store options. Unset values stay `None` so the engine applies its own defaults.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenOptions {
    pub provider: ProviderName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<Secret>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub specific_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vector_store: Option<VectorStoreKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lancedb: Option<LanceDbSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qdrant: Option<QdrantSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpenResult {
    Configured(Box<OpenOptions>),
    NotConfigured { reason: String },
}

/// The settings one provider can use, taken from its own section only.
#[derive(Default)]
struct ProviderSettings {
    api_key: Option<Secret>,
    base_url: Option<String>,
    region: Option<String>,
    profile: Option<String>,
    specific_provider: Option<String>,
}

/// What each provider cannot work without. Providers not listed have a default endpoint or use no key.
fn required_fields(provider: ProviderName) -> &'static [(RequiredField, &'static str)] {
    use RequiredField::{ApiKey, BaseUrl, Model};
    match provider {
        ProviderName::Openai => &[(ApiKey, "OpenAI API key (indexing.openai.apiKey)")],
        ProviderName::OpenaiCompatible => &[
            (BaseUrl, "base URL (indexing.openai-compatible.baseUrl)"),
            (Model, "model (indexing.model)"),
        ],
        ProviderName::Gemini => &[(ApiKey, "Gemini API key (indexing.gemini.apiKey)")],
        ProviderName::Mistral => &[(ApiKey, "Mistral API key (indexing.mistral.apiKey)")],
        ProviderName::VercelAiGateway => {
            &[(ApiKey, "Vercel AI Gateway API key (indexing.vercel-ai-gateway.apiKey)")]
        }
        ProviderName::Openrouter => &[(ApiKey, "OpenRouter API key (indexing.openrouter.apiKey)")],
        ProviderName::Voyage => &[(ApiKey, "Voyage API key (indexing.voyage.apiKey)")],
        ProviderName::Ollama | ProviderName::Bedrock => &[],
    }
}

#[derive(Clone, Copy)]
enum RequiredField {
    ApiKey,
    BaseUrl,
    Model,
}

fn settings_for(config: &IndexingConfig, provider: ProviderName) -> ProviderSettings {
    let mut settings = ProviderSettings::default();
    match provider {
        ProviderName::Openai => settings.api_key = section_key(config.openai.as_ref()),
        ProviderName::Ollama => {
            settings.base_url = config.ollama.as_ref().and_then(|s| s.base_url.clone())
        }
        ProviderName::OpenaiCompatible => {
            if let Some(section) = &config.openai_compatible {
                settings.api_key = section.api_key.clone();
                settings.base_url = section.base_url.clone();
            }
        }
        ProviderName::Gemini => settings.api_key = section_key(config.gemini.as_ref()),
        ProviderName::Mistral => settings.api_key = section_key(config.mistral.as_ref()),
        ProviderName::VercelAiGateway => {
            settings.api_key = section_key(config.vercel_ai_gateway.as_ref())
        }
        ProviderName::Bedrock => {
            if let Some(section) = &config.bedrock {
                settings.region = section.region.clone();
                settings.profile = section.profile.clone();
            }
        }
        ProviderName::Openrouter => {
            if let Some(section) = &config.openrouter {
                settings.api_key = section.api_key.clone();
                settings.specific_provider = section.specific_provider.clone();
            }
        }
        ProviderName::Voyage => settings.api_key = section_key(config.voyage.as_ref()),
    }
    settings
}

fn section_key(section: Option<&ApiKeySection>) -> Option<Secret> {
    section.and_then(|s| s.api_key.clone())
}

/// The first missing requirement as a plain sentence. Empty strings count as missing, as they do in the TypeScript.
fn missing_requirement(
    provider: ProviderName,
    settings: &ProviderSettings,
    model: Option<&str>,
) -> Option<String> {
    let is_set = |value: Option<&str>| value.is_some_and(|v| !v.is_empty());
    required_fields(provider).iter().find_map(|(field, label)| {
        let present = match field {
            RequiredField::ApiKey => {
                settings.api_key.as_ref().is_some_and(|k| !k.expose().is_empty())
            }
            RequiredField::BaseUrl => is_set(settings.base_url.as_deref()),
            RequiredField::Model => is_set(model),
        };
        (!present).then(|| format!("Indexing needs a {label} for provider {}.", provider.as_str()))
    })
}

/// Turns a parsed config into embedder and store options. The reason never includes a secret value.
pub fn open_options(config: &IndexingConfig) -> OpenResult {
    let provider = config.provider.unwrap_or(ProviderName::Openai);
    let model = config.model.clone();
    let settings = settings_for(config, provider);
    if let Some(reason) = missing_requirement(provider, &settings, model.as_deref()) {
        return OpenResult::NotConfigured { reason };
    }
    OpenResult::Configured(Box::new(OpenOptions {
        provider,
        model,
        api_key: settings.api_key,
        base_url: settings.base_url,
        region: settings.region,
        profile: settings.profile,
        specific_provider: settings.specific_provider,
        dimension: config.dimension,
        vector_store: config.vector_store,
        lancedb: config.lancedb.clone(),
        qdrant: config.qdrant.clone(),
        extensions: config.file_extensions.clone(),
        batch_size: config.embedding_batch_size,
        retries: config.scanner_max_batch_retries,
        min_score: config.search_min_score,
        max_results: config.search_max_results,
    }))
}
