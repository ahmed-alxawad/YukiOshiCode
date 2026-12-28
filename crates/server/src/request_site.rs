//! The Sec-Fetch-Site rule of the TypeScript `request-site.ts`.
//!
//! API routes are called by scripts and native clients, not opened as pages from other sites. A request marked
//! cross-site or same-site may navigate to the API only if it is an artifact view, and may call the API only from an
//! allowed origin. Requests without Fetch Metadata pass.

use crate::cors::is_allowed_request_origin;

/// The request headers this rule reads.
#[derive(Debug, Default, Clone, Copy)]
pub struct SiteHeaders<'a> {
    pub sec_fetch_site: Option<&'a str>,
    pub sec_fetch_mode: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub host: Option<&'a str>,
}

/// Whether the request is refused. `url` is the raw request target.
pub fn rejected(url: &str, headers: SiteHeaders<'_>, cors: &[String]) -> bool {
    if !matches!(headers.sec_fetch_site, Some("cross-site" | "same-site")) {
        return false;
    }
    let pathname = request_pathname(url).to_lowercase();
    if pathname != "/api" && !pathname.starts_with("/api/") {
        return false;
    }
    if is_artifact_view(&pathname) {
        return false;
    }
    if headers.sec_fetch_mode == Some("navigate") {
        return true;
    }
    headers.origin.is_some() && !is_allowed_request_origin(headers.origin, headers.host, cors)
}

/// `/api/experimental/artifacts/<id>/view` and anything below it, the only API pages opened from other sites.
fn is_artifact_view(pathname: &str) -> bool {
    let Some(rest) = pathname.strip_prefix("/api/experimental/artifacts/") else {
        return false;
    };
    let Some((id, after)) = rest.split_once('/') else {
        return false;
    };
    if id.is_empty() {
        return false;
    }
    after == "view" || after.starts_with("view/")
}

/// The path the TypeScript code compares: origin removed, cut at `?`, `;` or `#`, percent-decoded like `decodeURI`,
/// and with runs of slashes collapsed. A string that does not decode is used as it is.
pub fn request_pathname(url: &str) -> String {
    let without_origin = strip_authority(url);
    let raw = without_origin.split(['?', ';', '#']).next().unwrap_or("");
    let decoded = decode_uri(raw).unwrap_or_else(|| raw.to_owned());
    collapse_slashes(&decoded)
}

/// Removes a leading `scheme://host` the way `replace(/^[^/]*\/\/[^/]*/, "")` does.
fn strip_authority(url: &str) -> &str {
    if url.starts_with('/') {
        return url;
    }
    let Some(first_slash) = url.find('/') else {
        return url;
    };
    let rest = &url[first_slash..];
    let Some(after_double) = rest.strip_prefix("//") else {
        return url;
    };
    match after_double.find('/') {
        Some(index) => &after_double[index..],
        None => "",
    }
}

fn collapse_slashes(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut previous_slash = false;
    for c in value.chars() {
        if c == '/' {
            if !previous_slash {
                out.push(c);
            }
            previous_slash = true;
        } else {
            out.push(c);
            previous_slash = false;
        }
    }
    out
}

/// Characters `decodeURI` leaves encoded.
const RESERVED: &[u8] = b";/?:@&=+$,#";

/// The JavaScript `decodeURI` function. `None` where it would throw: a malformed escape or invalid UTF-8.
pub fn decode_uri(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            out.push(bytes[index]);
            index += 1;
            continue;
        }
        let first = escape_byte(bytes, index)?;
        if first < 0x80 {
            if RESERVED.contains(&first) {
                out.extend_from_slice(&bytes[index..index + 3]);
            } else {
                out.push(first);
            }
            index += 3;
            continue;
        }
        let width = utf8_width(first)?;
        let mut sequence = vec![first];
        for offset in 1..width {
            sequence.push(escape_byte(bytes, index + 3 * offset)?);
        }
        std::str::from_utf8(&sequence).ok()?;
        out.extend_from_slice(&sequence);
        index += 3 * width;
    }
    String::from_utf8(out).ok()
}

/// The byte value of the `%XX` escape starting at `index`.
fn escape_byte(bytes: &[u8], index: usize) -> Option<u8> {
    if bytes.get(index) != Some(&b'%') {
        return None;
    }
    let high = hex_value(*bytes.get(index + 1)?)?;
    let low = hex_value(*bytes.get(index + 2)?)?;
    Some(high * 16 + low)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// How many bytes a UTF-8 sequence starting with `lead` has. `None` for a byte that cannot start one.
fn utf8_width(lead: u8) -> Option<usize> {
    match lead {
        0xC0..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF7 => Some(4),
        _ => None,
    }
}
