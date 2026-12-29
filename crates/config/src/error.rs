//! The error type of the settings loader. Messages never repeat a setting's value, because it may be a secret.

use std::path::PathBuf;

/// Why a settings file, folder or store could not be read or understood.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A file or folder could not be read. Other than "not found", such an error is never treated as "no file".
    #[error("could not read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The text is not JSON with comments and trailing commas.
    #[error("settings are not valid JSON with comments (line {line}, column {column})")]
    Jsonc { line: usize, column: usize },
    /// The front matter cannot be read as YAML, or uses a script engine that is refused.
    #[error("{0}")]
    FrontMatter(String),
    /// A `--agents` value was refused. The text is the reason shown to the user.
    #[error("{0}")]
    Session(String),
    /// Git did not answer in time, so the project's files cannot be listed.
    #[error(
        "The project's files could not be checked in time, so its trust could not be decided. Run the command again, or raise YUKIOSHI_GIT_TIMEOUT_MS for a very large repository."
    )]
    ProjectFilesUnchecked,
}

impl ConfigError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io { path: path.into(), source }
    }
}
