//! Errors of reading permission values from text.

/// A value that is not one of the permission words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("unknown permission mode: {0}")]
    UnknownMode(String),
    #[error("unknown permission effect: {0}")]
    UnknownEffect(String),
}
