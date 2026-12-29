//! Failed HTTP responses as [`AiError`]s: what the executor reports and whether to send again.

use std::collections::BTreeMap;

use crate::error::{AiError, ErrorKind, HttpContext};

use super::classify::{Failure, classify};
use super::provider_body::message_in_text;

/// Bodies are cut to this many characters in the message; the whole body stays on the error.
const MAX_BODY_CHARS: usize = 2000;

/// Largest integer a JavaScript number holds exactly; delays are clamped to it.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// The header names a response carries, lower-cased, as the diagnostics keep them.
pub type Headers = BTreeMap<String, String>;

/// Lower-cases the names of a response's headers; a repeated name keeps its last value.
pub fn normalize_headers<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Headers {
    pairs.into_iter().map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned())).collect()
}

/// A response that answered with an error status.
pub struct FailedResponse<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub status: u16,
    /// Lower-cased names, as [`normalize_headers`] makes them.
    pub headers: &'a Headers,
    /// The whole body, when it could be read.
    pub body: Option<&'a str>,
    /// The current time in Unix milliseconds, for an HTTP-date `retry-after`.
    pub now_unix_ms: i64,
}

/// The error a failed response reports.
pub fn failed_response(response: &FailedResponse<'_>) -> AiError {
    let message = provider_message(response.method, response.url, response.status, response.body);
    let failure = Failure {
        message,
        status: Some(response.status),
        raw_body: response.body.map(str::to_owned),
        data: None,
        http: Some(HttpContext {
            url: response.url.to_owned(),
            status: response.status,
            headers: response.headers.clone(),
        }),
        retry_after_ms: retry_after_ms(response.headers, response.now_unix_ms),
    };
    classify(failure)
}

/// The message for a failed response: the provider's own message, else its body, else the
/// request target without its query, which can carry a key.
pub fn provider_message(method: &str, url: &str, status: u16, body: Option<&str>) -> String {
    let fallback = format!("Provider request failed with HTTP {status}");
    let text = body.map_or("", str::trim);
    if let Some(message) = message_in_text(text) {
        return message;
    }
    if text.is_empty() || is_markup(text) {
        return match url.is_empty() {
            true => fallback,
            false => format!("{fallback} ({method} {})", request_target(url)),
        };
    }
    format!("{fallback}: {}", truncate_chars(text, MAX_BODY_CHARS))
}

/// Gateway and proxy error pages are HTML, which explains nothing to the user.
fn is_markup(text: &str) -> bool {
    let head = text.get(..9).unwrap_or(text).to_ascii_lowercase();
    head.starts_with("<!doctype") || head.starts_with("<html")
}

fn truncate_chars(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        None => text.to_owned(),
        Some((cut, _)) => format!("{}…", &text[..cut]),
    }
}

/// The origin and path of a URL, without its query, fragment or user name and password.
pub fn request_target(url: &str) -> String {
    let without_fragment = url.split('#').next().unwrap_or_default();
    let Some(scheme_end) = without_fragment.find("://") else {
        return without_fragment.split('?').next().unwrap_or_default().to_owned();
    };
    let (scheme, rest) = without_fragment.split_at(scheme_end + 3);
    let rest = rest.split('?').next().unwrap_or_default();
    let path_start = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(path_start);
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let path = if path.is_empty() { "/" } else { path };
    format!("{scheme}{host}{path}")
}

/// Whether an error is worth sending again. A `x-should-retry` header on the failed response
/// decides when it is present; otherwise the class decides.
pub fn is_retryable(error: &AiError) -> bool {
    let hint = retry_hint(error);
    match error.kind {
        ErrorKind::RateLimit | ErrorKind::Provider | ErrorKind::IncompleteStream => {
            hint.unwrap_or(true)
        }
        ErrorKind::Timeout | ErrorKind::Network => hint.unwrap_or(true),
        ErrorKind::QuotaExceeded => {
            let free_go_refusal =
                error.body.as_deref().is_some_and(|body| body.contains("FreeLimitGoActiveError"));
            !free_go_refusal && hint.unwrap_or(false)
        }
        ErrorKind::Cancelled | ErrorKind::ProviderConfiguration => false,
        _ => hint.unwrap_or(false),
    }
}

/// The `x-should-retry` answer, only for a failed response: a stream that drops after a 200
/// says nothing about itself.
fn retry_hint(error: &AiError) -> Option<bool> {
    let http = error.http.as_deref()?;
    if http.status < 400 {
        return None;
    }
    match http.headers.get("x-should-retry").map(String::as_str) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

/// The current time in Unix milliseconds.
pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/// Whether an error is a context overflow.
pub fn is_context_overflow(error: &AiError) -> bool {
    error.kind == ErrorKind::ContextOverflow
}

/// The delay the provider asked for: `retry-after-ms`, else `retry-after` in seconds or as an
/// HTTP date. Clamped to a safe, non-negative whole number of milliseconds.
pub fn retry_after_ms(headers: &Headers, now_unix_ms: i64) -> Option<u64> {
    if let Some(millis) = finite_number(headers.get("retry-after-ms").map(String::as_str)) {
        return Some(clamp_millis(millis));
    }
    let value = headers.get("retry-after")?.trim();
    if let Some(seconds) = finite_number(Some(value)) {
        return Some(clamp_millis(seconds * 1000.0));
    }
    let date = parse_http_date(value)?;
    Some(clamp_millis((date - now_unix_ms) as f64))
}

/// A trimmed, non-empty header value that reads as a finite number.
fn finite_number(value: Option<&str>) -> Option<f64> {
    let text = value?.trim();
    let number: f64 = text.parse().ok()?;
    number.is_finite().then_some(number)
}

fn clamp_millis(millis: f64) -> u64 {
    let rounded = millis.ceil().max(0.0);
    if rounded >= MAX_SAFE_INTEGER as f64 { MAX_SAFE_INTEGER } else { rounded as u64 }
}

/// The rate-limit headers a provider sends, grouped by what they say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimitDetails {
    pub limit: BTreeMap<String, String>,
    pub remaining: BTreeMap<String, String>,
    pub reset: BTreeMap<String, String>,
}

/// The rate-limit details of a response, or `None` when it sent none.
pub fn rate_limit_details(headers: &Headers) -> Option<RateLimitDetails> {
    let mut details = RateLimitDetails::default();
    for (name, value) in headers {
        if let Some((field, key)) = rate_limit_field(name) {
            let target = match field {
                RateField::Limit => &mut details.limit,
                RateField::Remaining => &mut details.remaining,
                RateField::Reset => &mut details.reset,
            };
            target.insert(key.to_owned(), value.clone());
        }
    }
    let empty =
        details.limit.is_empty() && details.remaining.is_empty() && details.reset.is_empty();
    (!empty).then_some(details)
}

#[derive(Clone, Copy)]
enum RateField {
    Limit,
    Remaining,
    Reset,
}

/// `x-ratelimit-<field>-<key>` (OpenAI) and `anthropic-ratelimit-<key>-<field>`.
fn rate_limit_field(name: &str) -> Option<(RateField, &str)> {
    const OPENAI: [(&str, RateField); 3] = [
        ("x-ratelimit-limit-", RateField::Limit),
        ("x-ratelimit-remaining-", RateField::Remaining),
        ("x-ratelimit-reset-", RateField::Reset),
    ];
    for (prefix, field) in OPENAI {
        if let Some(key) = name.strip_prefix(prefix).filter(|key| !key.is_empty()) {
            return Some((field, key));
        }
    }
    let rest = name.strip_prefix("anthropic-ratelimit-")?;
    [
        ("-limit", RateField::Limit),
        ("-remaining", RateField::Remaining),
        ("-reset", RateField::Reset),
    ]
    .into_iter()
    .find_map(|(suffix, field)| {
        let key = rest.strip_suffix(suffix)?;
        (!key.is_empty()).then_some((field, key))
    })
}

/// Unix milliseconds of an IMF-fixdate such as `Sun, 06 Nov 1994 08:49:37 GMT`.
pub fn parse_http_date(value: &str) -> Option<i64> {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = value.split_ascii_whitespace();
    let _weekday = parts.next()?;
    let day: i64 = parts.next()?.parse().ok()?;
    let month_name = parts.next()?;
    let year: i64 = parts.next()?.parse().ok()?;
    let clock = parts.next()?;
    if parts.next()? != "GMT" || parts.next().is_some() {
        return None;
    }
    let month = MONTHS.iter().position(|name| *name == month_name)? as i64 + 1;
    let mut fields = clock.split(':').map(str::parse::<i64>);
    let (hour, minute, second) = (fields.next()?.ok()?, fields.next()?.ok()?, fields.next()?.ok()?);
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_query_and_credentials_from_targets() {
        assert_eq!(
            request_target("https://u:p@host.test/v1/chat?key=secret#frag"),
            "https://host.test/v1/chat"
        );
        assert_eq!(request_target("https://host.test"), "https://host.test/");
        assert_eq!(request_target("not a url?key=1"), "not a url");
    }

    #[test]
    fn parses_imf_fixdate() {
        assert_eq!(parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777_000));
        assert_eq!(parse_http_date("nonsense"), None);
    }
}
