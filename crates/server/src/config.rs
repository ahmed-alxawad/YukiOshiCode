use std::fmt;

use crate::error::ServerError;

pub const DEFAULT_USERNAME: &str = "yukioshi";
/// The first port tried when none is given, as in the TypeScript server.
pub const FIRST_PORT: u16 = 4096;
const UPSTREAM_PREFIX: &str = "http://127.0.0.1:";

/// A secret string. Its Debug output is redacted, so it cannot leak through `{:?}` in logs.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// The one upstream TypeScript service. Only `http://127.0.0.1:<port>` is accepted, so the connect target is
/// fixed when the server starts and no request can change it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    port: u16,
}

impl Upstream {
    pub fn parse(value: &str) -> Result<Self, ServerError> {
        let digits = value.strip_prefix(UPSTREAM_PREFIX).ok_or(ServerError::InvalidUpstream)?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(ServerError::InvalidUpstream);
        }
        let port: u16 = digits.parse().map_err(|_| ServerError::InvalidUpstream)?;
        if port == 0 {
            return Err(ServerError::InvalidUpstream);
        }
        Ok(Self { port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The authority the proxy connects to. Built from the port alone, never from a request.
    pub fn authority(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}

/// Everything the front needs at start. The password is required; there is no way to run without one.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub password: Secret,
    pub username: String,
    /// `None` picks the first free port from [`FIRST_PORT`].
    pub port: Option<u16>,
    pub upstream: Upstream,
    /// Extra origins allowed by CORS and the origin check, as the TypeScript `cors` option.
    pub cors: Vec<String>,
    /// Apply the Host check even with a password. The TypeScript server skips it then; the front does not.
    pub strict_host: bool,
    pub version: String,
    /// Whether machine links are on. A machine link takes no password, so it is exempt only when this is set.
    pub machines: bool,
}

impl ServerConfig {
    pub fn new(password: Secret, upstream: Upstream) -> Result<Self, ServerError> {
        if password.is_empty() {
            return Err(ServerError::MissingPassword);
        }
        Ok(Self {
            password,
            username: DEFAULT_USERNAME.to_owned(),
            port: None,
            upstream,
            cors: Vec::new(),
            strict_host: true,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            machines: false,
        })
    }
}
