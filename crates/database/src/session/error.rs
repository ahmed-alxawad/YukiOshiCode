use thiserror::Error;

/// Why a session read or write failed. Storage and JSON failures keep their cause; a row that already exists or a
/// stored JSON column that cannot be read is reported as such rather than guessed at.
#[derive(Debug, Error)]
pub enum SessionError {
    #[error("Storage error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Stored JSON could not be read or written: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Session {0} already exists")]
    AlreadyExists(String),
    #[error("{0}")]
    Invalid(String),
}
