//! Origin and Host rules of the TypeScript `cors.ts`.

use url::Url;

const YUKIOSHI_SUFFIX: &str = ".yukioshi.com";

/// Whether a browser origin may read responses or make unsafe calls. A missing origin is allowed.
pub fn is_allowed_cors_origin(origin: Option<&str>, cors: &[String]) -> bool {
    let Some(origin) = origin.filter(|value| !value.is_empty()) else {
        return true;
    };
    if origin.starts_with("http://localhost:") || origin.starts_with("http://127.0.0.1:") {
        return true;
    }
    if origin.starts_with("oc://renderer") {
        return true;
    }
    if matches!(origin, "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost")
    {
        return true;
    }
    if is_yukioshi_origin(origin) {
        return true;
    }
    cors.iter().any(|allowed| allowed == origin)
}

/// `https://` followed by zero or more `label.` and then `yukioshi.com`, the TypeScript pattern.
fn is_yukioshi_origin(origin: &str) -> bool {
    let Some(host) = origin.strip_prefix("https://") else {
        return false;
    };
    if host == "yukioshi.com" {
        return true;
    }
    let Some(labels) = host.strip_suffix(YUKIOSHI_SUFFIX) else {
        return false;
    };
    !labels.is_empty() && labels.split('.').all(is_label)
}

fn is_label(label: &str) -> bool {
    !label.is_empty()
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Whether an origin may call a route: the same host as the request, or an allowed CORS origin.
pub fn is_allowed_request_origin(
    origin: Option<&str>,
    host: Option<&str>,
    cors: &[String],
) -> bool {
    let Some(origin) = origin.filter(|value| !value.is_empty()) else {
        return true;
    };
    let same_host = host
        .filter(|value| !value.is_empty())
        .is_some_and(|host| origin_host(origin).is_some_and(|origin_host| origin_host == host));
    if same_host {
        return true;
    }
    is_allowed_cors_origin(Some(origin), cors)
}

/// The `host` of a WHATWG URL: the hostname, then `:port` when the port is not the scheme's default.
fn origin_host(origin: &str) -> Option<String> {
    let url = Url::parse(origin).ok()?;
    let name = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    })
}

/// Whether the listen address is a loopback name or IP literal.
pub fn is_loopback_bind(hostname: Option<&str>) -> bool {
    let Some(hostname) = hostname.filter(|value| !value.is_empty()) else {
        return false;
    };
    let host = hostname.to_ascii_lowercase();
    if matches!(host.as_str(), "localhost" | "::1" | "[::1]") {
        return true;
    }
    is_ipv4_loopback(&host)
}

fn is_ipv4_loopback(host: &str) -> bool {
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && is_octet(octets[0])
        && octets[0].parse::<u32>() == Ok(127)
        && octets.iter().all(|o| is_octet(o))
}

/// One to three decimal digits, at most 255, as the TypeScript checks.
fn is_octet(text: &str) -> bool {
    (1..=3).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && text.parse::<u32>().is_ok_and(|v| v <= 255)
}

/// Whether a Host header names this machine or an allowed origin. A missing Host is allowed, as in the TypeScript code.
pub fn is_allowed_host(host: Option<&str>, cors: &[String]) -> bool {
    let Some(host) = host.filter(|value| !value.is_empty()) else {
        return true;
    };
    if host.chars().any(is_forbidden_host_char) {
        return false;
    }
    let Some(name) = host_name(host) else {
        return false;
    };
    if name == "localhost" || name.ends_with(".localhost") {
        return true;
    }
    if name.starts_with('[') && name.ends_with(']') {
        return true;
    }
    if is_ipv4_literal(&name) {
        return true;
    }
    cors.iter().any(|origin| origin_name(origin).is_some_and(|allowed| allowed == name))
}

/// Characters that never belong in a Host value: backslash, slash, `?`, `#`, `@` and whitespace.
fn is_forbidden_host_char(c: char) -> bool {
    matches!(c, '\\' | '/' | '?' | '#' | '@') || c.is_whitespace() || c == '\u{feff}'
}

/// The lower-case hostname that `new URL("http://" + host)` gives, without a trailing dot. `None` if it does not parse
/// or carries credentials.
fn host_name(host: &str) -> Option<String> {
    let url = Url::parse(&format!("http://{host}")).ok()?;
    if !url.username().is_empty() || url.password().is_some_and(|p| !p.is_empty()) {
        return None;
    }
    normalize_name(url.host_str()?)
}

fn origin_name(origin: &str) -> Option<String> {
    let url = Url::parse(origin).ok()?;
    normalize_name(url.host_str()?)
}

fn normalize_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    Some(lower.strip_suffix('.').unwrap_or(&lower).to_owned())
}

fn is_ipv4_literal(name: &str) -> bool {
    let octets: Vec<&str> = name.split('.').collect();
    octets.len() == 4 && octets.iter().all(|o| is_octet(o))
}
