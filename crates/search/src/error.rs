use std::io;
use std::path::PathBuf;

/// Everything that can stop a scan, a read or a split. Each message is meant for the person using the editor.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The folder is a file system root, the home folder or a folder above the home folder.
    #[error("{0}")]
    RefusedRoot(String),
    #[error("File extension list must not be empty")]
    EmptyExtensions,
    #[error("Path escapes the workspace root: {0}")]
    EscapesRoot(String),
    #[error("could not read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Invalid ignore rule in {0}")]
    IgnoreRule(String),
    #[error("tree-sitter could not load the {0} grammar")]
    Grammar(&'static str),
    #[error("tree-sitter returned no tree for {0}")]
    NoTree(&'static str),
    #[error("Failed to connect to Qdrant at {url}")]
    QdrantConnect {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("Qdrant {method} {path} failed with {status}: {detail}")]
    QdrantStatus { method: &'static str, path: String, status: u16, detail: String },
    #[error("{0}")]
    Engine(String),
    #[error("{0}")]
    Watch(String),
    #[error("Qdrant sent a reply that is not JSON: {0}")]
    QdrantReply(#[source] serde_json::Error),
    #[error("Missing required setting: indexing.{0}")]
    MissingSetting(String),
    #[error("Missing required setting: indexing.model (no default for {0})")]
    MissingModel(String),
    #[error("No endpoint for provider {0}")]
    NoEndpoint(String),
    #[error("indexing.openai-compatible.baseUrl is not a valid URL")]
    InvalidBaseUrl,
    #[error("{label} embedding request failed with HTTP {status}")]
    EmbedStatus { label: String, status: u16 },
    #[error("{label} embedding request could not be sent")]
    EmbedSend {
        label: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("{label} returned a body that is not JSON")]
    EmbedBody {
        label: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("{label} response has no vector list")]
    EmbedNoVectors { label: String },
    #[error("{label} response has no data array")]
    EmbedNoData { label: String },
    #[error("{label} returned {got} vectors for {expected} texts")]
    EmbedCount { label: String, got: usize, expected: usize },
    #[error("{label} returned vectors with a malformed or mixed shape")]
    EmbedShape { label: String },
}

pub type Result<T> = std::result::Result<T, Error>;
