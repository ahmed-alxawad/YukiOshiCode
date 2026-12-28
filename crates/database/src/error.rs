use std::path::PathBuf;

/// Why the database could not be opened or brought up to date.
#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error("Storage couldn't be read or written: {0}")]
    Io(#[from] std::io::Error),
    #[error("Storage error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Timed out waiting for lock: {0}")]
    LockTimeout(String),
    #[error("Database is not empty and has no session table")]
    NotEmpty,
    #[error("Database has migrations this version does not know: {}", .0.join(", "))]
    UnknownMigrations(Vec<String>),
    #[error("Legacy migration timestamp {0} does not match any known migration")]
    UnknownJournalEntry(i64),
    #[error(
        "Legacy credentials file {} must first be opened by the older version, which imports it; this version does not import credentials",
        .0.display()
    )]
    LegacyCredentials(PathBuf),
    #[error("Previous V2 database contains V1-only session history")]
    V1OnlyHistory,
    #[error("Database path is empty")]
    EmptyPath,
}
