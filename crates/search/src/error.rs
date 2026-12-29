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
}

pub type Result<T> = std::result::Result<T, Error>;
