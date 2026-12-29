//! Shared types: the embedding provider names and the chunk that the splitter returns.

use serde::{Deserialize, Serialize};

/// The embedding providers, with the names used in the configuration file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderName {
    Openai,
    Ollama,
    OpenaiCompatible,
    Gemini,
    Mistral,
    VercelAiGateway,
    Bedrock,
    Openrouter,
    Voyage,
}

impl ProviderName {
    /// The name as written in the configuration file and in messages.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Ollama => "ollama",
            Self::OpenaiCompatible => "openai-compatible",
            Self::Gemini => "gemini",
            Self::Mistral => "mistral",
            Self::VercelAiGateway => "vercel-ai-gateway",
            Self::Bedrock => "bedrock",
            Self::Openrouter => "openrouter",
            Self::Voyage => "voyage",
        }
    }
}

/// A piece of a file. Lines are 1-based and inclusive; the path uses forward slashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    pub path: String,
    #[serde(rename = "startLine")]
    pub start_line: usize,
    #[serde(rename = "endLine")]
    pub end_line: usize,
    pub text: String,
}
