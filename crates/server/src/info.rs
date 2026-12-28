//! Bodies and status codes of the own routes, matching the TypeScript `process.ts` and `handlers/server.ts`.

use hyper::StatusCode;
use serde_json::{Value, json};

use crate::status::State;

/// What the front reports about itself.
#[derive(Debug, Clone)]
pub struct Identity {
    pub version: String,
    pub port: u16,
    pub tmp: String,
}

/// The `/api/info` answer for a state: status code, optional `retry-after`, and body.
///
/// While the service is starting or stopping the body has no hostname, as in the TypeScript starting path. A ready
/// service adds the machine's name when the system exposes one.
pub fn info_response(state: State, identity: &Identity) -> (StatusCode, bool, Value) {
    let urls = vec![format!("http://127.0.0.1:{}", identity.port)];
    let base = json!({
        "version": identity.version,
        "pid": std::process::id(),
        "urls": urls,
        "paths": { "tmp": identity.tmp },
    });
    match state {
        State::Ready => (StatusCode::OK, false, with_hostname(base)),
        State::Failed => (StatusCode::INTERNAL_SERVER_ERROR, false, base),
        State::Starting | State::Stopping => (StatusCode::SERVICE_UNAVAILABLE, true, base),
    }
}

fn with_hostname(mut body: Value) -> Value {
    if let (Some(name), Value::Object(map)) = (machine_name(), &mut body) {
        map.insert("hostname".to_owned(), Value::String(name));
    }
    body
}

/// The machine's name from the environment or `/etc/hostname`. `None` when neither gives one.
fn machine_name() -> Option<String> {
    let from_env = ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok())
        .filter(|name| !name.trim().is_empty());
    from_env
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname").ok().map(|name| name.trim().to_owned())
        })
        .filter(|name| !name.is_empty())
}

/// The body of `GET /api/health`.
pub fn health_body(version: &str) -> Value {
    json!({ "healthy": true, "version": version })
}

/// The body of `GET /api/version`.
pub fn version_body(version: &str) -> Value {
    json!({ "version": version })
}
