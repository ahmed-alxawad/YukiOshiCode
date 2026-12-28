//! Credentials and signed tokens, in the format of the TypeScript `auth.ts`.
//!
//! A session token is `<seconds>.<mac>` and a file ticket is `<expiry seconds>.<mac>`, both signed with a key derived
//! from the server password, so changing the password revokes them. Every secret comparison is constant time.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::config::{Secret, ServerConfig};

/// RFC 6265bis caps browser cookie Max-Age at 400 days.
pub const SESSION_COOKIE_SECONDS: u64 = 400 * 24 * 60 * 60;
pub const FILE_TICKET_TTL_SECONDS: u64 = 60 * 60;
const SESSION_KEY: &str = "yukioshi-session-v1";
const FILE_TICKET_KEY: &str = "yukioshi-machine-file-v1";
/// The largest integer JavaScript represents exactly; the TypeScript check uses `Number.isSafeInteger`.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

type HmacSha256 = Hmac<Sha256>;

/// A username and password pair as sent by a client.
#[derive(Debug)]
pub struct Credential {
    pub username: String,
    pub password: Secret,
}

impl Credential {
    /// Decodes `base64(username:password)`. Anything that does not decode is `None`, which is refused.
    pub fn from_base64(encoded: &str) -> Option<Self> {
        let bytes = STANDARD.decode(encoded).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let (username, password) = text.split_once(':')?;
        Some(Self { username: username.to_owned(), password: Secret::new(password) })
    }
}

/// The part of the configuration that authentication needs.
#[derive(Clone, Debug)]
pub struct Auth {
    password: Secret,
    username: String,
}

impl Auth {
    pub fn new(password: Secret, username: impl Into<String>) -> Self {
        Self { password, username: username.into() }
    }

    pub fn from_config(config: &ServerConfig) -> Self {
        Self::new(config.password.clone(), config.username.clone())
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    /// An empty password is treated as no password, and then nothing is authorized.
    fn expected(&self) -> Option<&[u8]> {
        if self.password.is_empty() { None } else { Some(self.password.expose().as_bytes()) }
    }

    /// Whether the credential is the server password or a session token.
    pub fn authorized(&self, credential: &Credential) -> bool {
        let Some(expected) = self.expected() else {
            return false;
        };
        if credential.username != self.username {
            return false;
        }
        let password = credential.password.expose();
        equal_secret(password.as_bytes(), expected) || self.verify_session(password)
    }

    /// Issues a session token that does not expire on its own. `now_ms` is the current time in milliseconds.
    pub fn issue_session(&self, now_ms: u64) -> Option<String> {
        let password = self.expected()?;
        let stamp = (now_ms / 1000).checked_add(SESSION_COOKIE_SECONDS)?.to_string();
        let mac = sign(password, &stamp, SESSION_KEY)?;
        Some(format!("{stamp}.{mac}"))
    }

    pub fn verify_session(&self, token: &str) -> bool {
        let Some(password) = self.expected() else {
            return false;
        };
        verify_signature(token, |stamp| sign(password, stamp, SESSION_KEY)).is_some()
    }

    /// Issues a ticket for one machine path. Returns the ticket and its expiry in milliseconds.
    pub fn issue_file_ticket(&self, path: &str, now_ms: u64) -> Option<(String, u64)> {
        let password = self.expected()?;
        let expires = (now_ms / 1000).checked_add(FILE_TICKET_TTL_SECONDS)?;
        let stamp = expires.to_string();
        let mac = sign(password, &file_payload(&stamp, path), FILE_TICKET_KEY)?;
        Some((format!("{stamp}.{mac}"), expires.checked_mul(1000)?))
    }

    /// Whether the ticket is genuine for this path and has not expired at `now_ms`.
    pub fn verify_file_ticket(&self, ticket: &str, path: &str, now_ms: u64) -> bool {
        let Some(password) = self.expected() else {
            return false;
        };
        let expires = verify_signature(ticket, |stamp| {
            sign(password, &file_payload(stamp, path), FILE_TICKET_KEY)
        });
        matches!(expires, Some(seconds) if seconds.checked_mul(1000).is_some_and(|ms| ms > now_ms))
    }
}

fn file_payload(stamp: &str, path: &str) -> String {
    format!("{stamp}\n{path}")
}

/// Compares two secrets through their SHA-256 digests, so the comparison takes the same time for any lengths.
fn equal_secret(actual: &[u8], expected: &[u8]) -> bool {
    let left = Sha256::digest(actual);
    let right = Sha256::digest(expected);
    bool::from(left.ct_eq(&right))
}

/// Checks `<digits>.<mac>` and returns the timestamp. The digits are used exactly as written, as in the TypeScript code.
fn verify_signature(token: &str, mac: impl Fn(&str) -> Option<String>) -> Option<u64> {
    let (stamp, actual) = token.split_once('.')?;
    if actual.contains('.') || stamp.is_empty() || !stamp.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let timestamp: u64 = stamp.parse().ok()?;
    if timestamp > MAX_SAFE_INTEGER {
        return None;
    }
    let expected = mac(stamp)?;
    bool::from(expected.as_bytes().ct_eq(actual.as_bytes())).then_some(timestamp)
}

/// `base64url(HMAC(HMAC(password, label), payload))`, the same keyed MAC as the TypeScript code.
fn sign(password: &[u8], payload: &str, label: &str) -> Option<String> {
    let mut outer = HmacSha256::new_from_slice(password).ok()?;
    outer.update(label.as_bytes());
    let key = outer.finalize().into_bytes();
    let mut inner = HmacSha256::new_from_slice(&key).ok()?;
    inner.update(payload.as_bytes());
    Some(URL_SAFE_NO_PAD.encode(inner.finalize().into_bytes()))
}
