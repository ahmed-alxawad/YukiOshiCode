//! What a tool hands back to the model.

use serde_json::Value;

/// A file sent along with the text, such as an image or a PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub uri: String,
    pub mime: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolOutput {
    /// The text the model sees.
    pub text: String,
    pub files: Vec<Attachment>,
    /// Data for the user interface only; the model never sees it.
    pub metadata: Value,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }
}

/// A failed call. The message is what the model sees.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }
}

impl From<crate::host::Denied> for ToolError {
    fn from(denied: crate::host::Denied) -> Self {
        Self::new(denied.message)
    }
}
