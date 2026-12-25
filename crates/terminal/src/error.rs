use std::io;

pub type Result<T> = std::result::Result<T, TerminalError>;

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("no terminal {0}: it was closed, or its holder ended")]
    NotFound(String),
    #[error("terminals are not supported here yet: {0}")]
    Unsupported(&'static str),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("the terminal holder failed: {0}")]
    Holder(String),
    #[error("the terminal holder speaks another protocol version ({0}); stop its terminals first")]
    Version(u32),
    #[error("this attachment only watches; attach with control to type")]
    ReadOnly,
    #[error(transparent)]
    Io(#[from] io::Error),
}
