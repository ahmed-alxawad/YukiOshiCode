//! The raw request-target rules of the TypeScript `process.ts`, plus `URLSearchParams`-style query reading.
//!
//! The front acts only on targets that are plain origin-form paths. A `//host` prefix, dot segments, `;`, `#` or a
//! backslash in the path would let a router and a URL parser disagree about the route, so such targets are never
//! routed or forwarded.

/// A request target that passed the raw rules: a path starting with one `/`, and the text after `?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawTarget<'a> {
    pub path: &'a str,
    pub query: &'a str,
}

impl<'a> RawTarget<'a> {
    pub fn parse(raw: &'a str) -> Option<Self> {
        if !raw.starts_with('/') || raw.starts_with("//") {
            return None;
        }
        let (path, query) = match raw.split_once('?') {
            Some((path, query)) => (path, query),
            None => (raw, ""),
        };
        if path.contains([';', '#', '\\']) || path.split('/').any(is_dot_segment) {
            return None;
        }
        Some(Self { path, query })
    }

    /// The single non-empty value of a query parameter. Repeated or empty values count as absent.
    pub fn single_query_value(&self, name: &str) -> Option<String> {
        let values = query_values(self.query.split('#').next().unwrap_or(""), name);
        match values.as_slice() {
            [value] if !value.is_empty() => Some(value.clone()),
            _ => None,
        }
    }
}

/// The text after the first `?` of a raw request target, with any `#` part cut off.
pub fn query_after(raw: &str) -> &str {
    let query = raw.split_once('?').map_or("", |(_, query)| query);
    query.split('#').next().unwrap_or("")
}

/// Every value of a parameter in a query string, in order, as `URLSearchParams.getAll` gives them.
pub fn query_values(query: &str, name: &str) -> Vec<String> {
    form_pairs(query).into_iter().filter(|(key, _)| key == name).map(|(_, value)| value).collect()
}

/// `.`, `..`, `%2e` and `%2e%2e` in any letter case, and mixes of them, as the TypeScript pattern matches.
fn is_dot_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    matches!(lower.as_str(), "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e.")
}

/// Splits `a=1&b=2` the way `URLSearchParams` does: `+` is a space and each part is percent-decoded.
pub fn form_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (form_decode(key), form_decode(value))
        })
        .collect()
}

fn form_decode(text: &str) -> String {
    let spaced: Vec<u8> = text.bytes().map(|byte| if byte == b'+' { b' ' } else { byte }).collect();
    let mut out = Vec::with_capacity(spaced.len());
    let mut index = 0;
    while index < spaced.len() {
        match percent_byte(&spaced, index) {
            Some(value) => {
                out.push(value);
                index += 3;
            }
            None => {
                out.push(spaced[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_byte(bytes: &[u8], index: usize) -> Option<u8> {
    if bytes.get(index) != Some(&b'%') {
        return None;
    }
    let high = hex(*bytes.get(index + 1)?)?;
    let low = hex(*bytes.get(index + 2)?)?;
    Some(high * 16 + low)
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
