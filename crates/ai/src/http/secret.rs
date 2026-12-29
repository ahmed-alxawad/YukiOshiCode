//! A credential that never prints itself.

use std::fmt;

use serde::{Serialize, Serializer};

/// The text a secret shows wherever it is printed, serialised or logged.
pub const REDACTED: &str = "<redacted>";

/// An API key. `Debug`, `Display` and JSON all give `<redacted>`; [`Secret::expose`] is the only
/// way to read the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The key itself, for the one header that carries it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the value is the `<redacted>` placeholder a printed key leaves behind, not a key.
    pub fn is_placeholder(&self) -> bool {
        self.0 == REDACTED
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(REDACTED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_and_serialises_as_placeholder() {
        let key = Secret::new("sk-test-123");
        assert_eq!(format!("{key:?}"), "<redacted>");
        assert_eq!(format!("{key}"), "<redacted>");
        assert_eq!(serde_json::to_string(&key).ok().as_deref(), Some("\"<redacted>\""));
        assert_eq!(key.expose(), "sk-test-123");
    }

    #[test]
    fn detects_empty_and_placeholder_values() {
        assert!(Secret::new("").is_empty());
        assert!(Secret::new("<redacted>").is_placeholder());
        assert!(!Secret::new("sk").is_placeholder());
    }
}
