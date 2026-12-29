//! What can go wrong with a model call, in the classes the agent reacts to.

use std::collections::BTreeMap;

/// The class of a failure; the names are the ones the agent already knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    RateLimit,
    QuotaExceeded,
    ContextOverflow,
    PayloadTooLarge,
    MediaLimit,
    InvalidReasoning,
    InvalidRequest,
    Authentication,
    ContentFilter,
    /// The provider failed; sending again may work.
    Provider,
    /// The stream ended before the answer was complete.
    IncompleteStream,
    InvalidOutput,
    Timeout,
    Network,
    Unsupported,
    ProviderConfiguration,
    Cancelled,
}

impl ErrorKind {
    /// The tag the TypeScript errors carry.
    pub fn tag(self) -> &'static str {
        match self {
            Self::RateLimit => "RateLimit",
            Self::QuotaExceeded => "QuotaExceeded",
            Self::ContextOverflow => "ContextOverflow",
            Self::PayloadTooLarge => "PayloadTooLarge",
            Self::MediaLimit => "MediaLimit",
            Self::InvalidReasoning => "InvalidReasoning",
            Self::InvalidRequest => "InvalidRequest",
            Self::Authentication => "Authentication",
            Self::ContentFilter => "ContentFilter",
            Self::Provider | Self::IncompleteStream => "Provider",
            Self::InvalidOutput => "InvalidOutput",
            Self::Timeout => "Timeout",
            Self::Network => "Network",
            Self::Unsupported => "Unsupported",
            Self::ProviderConfiguration => "ProviderConfiguration",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// The failed response, without request headers, so no credential can ride along.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpContext {
    pub url: String,
    pub status: u16,
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct AiError {
    pub kind: ErrorKind,
    pub message: String,
    /// The provider's own error code.
    pub code: Option<String>,
    /// The response body or stream frame that carried the failure.
    pub body: Option<String>,
    pub http: Option<Box<HttpContext>>,
    pub retry_after_ms: Option<u64>,
}

impl AiError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            code: None,
            body: None,
            http: None,
            retry_after_ms: None,
        }
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidRequest, message)
    }

    /// Output from the provider that does not decode.
    pub fn invalid_output(message: impl Into<String>, body: Option<&str>) -> Self {
        let mut error = Self::new(ErrorKind::InvalidOutput, message);
        error.body = body.map(str::to_owned);
        error
    }

    pub fn with_code(mut self, code: Option<String>) -> Self {
        self.code = code;
        self
    }
}
