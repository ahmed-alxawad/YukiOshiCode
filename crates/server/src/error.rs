use std::io;

use crate::config::FIRST_PORT;

/// Errors from configuring or starting the front. Messages never contain the password or a token.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("the server password is missing or empty")]
    MissingPassword,
    #[error("the upstream must be an http://127.0.0.1:<port> address")]
    InvalidUpstream,
    #[error("the port must be between 1 and 65535")]
    InvalidPort,
    #[error("no free port from {FIRST_PORT} on 127.0.0.1")]
    NoFreePort,
    #[error("could not listen on 127.0.0.1:{port}: {source}")]
    Bind {
        port: u16,
        #[source]
        source: io::Error,
    },
    #[error("could not write the service file: {0}")]
    ServiceFile(#[source] io::Error),
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
}
