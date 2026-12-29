//! Errors of the key-binding layer. The texts match the TypeScript ones a user can see.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KeyError {
    /// Overrides that name no known command, e.g. an old name or a typo.
    #[error("{0}")]
    Unrecognized(String),
    /// An override whose shape is not a key, a binding object, or an array of them.
    #[error(
        "Invalid binding value for \"{name}\": expected false, a key, a binding object, or an array of keys/binding objects"
    )]
    InvalidValue { name: String },
}

/// Builds the message for unknown keys, singular or plural as the TypeScript does.
pub(crate) fn unrecognized(names: &[String]) -> KeyError {
    let plural = if names.len() == 1 { "" } else { "s" };
    KeyError::Unrecognized(format!("Unrecognized keybind{plural}: {}", names.join(", ")))
}
