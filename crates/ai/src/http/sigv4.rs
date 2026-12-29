//! AWS Signature Version 4 for header-signed JSON requests.
//!
//! Ported from the signing part of `packages/ai/src/protocols/utils/bedrock-auth.ts`, which hands the
//! arithmetic to aws4fetch's `AwsV4Signer`. Not ported here: reading credentials from the environment,
//! profile files or the keychain, presigned query URLs, and the S3 path rules (S3 is refused instead).

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Url;
use ring::{digest, hmac};
use thiserror::Error;

use super::secret::Secret;

const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const JSON_CONTENT_TYPE: &str = "application/json";
const DATE_HEADER: &str = "x-amz-date";
const BODY_HASH_HEADER: &str = "x-amz-content-sha256";
const SESSION_TOKEN_HEADER: &str = "x-amz-security-token";
/// Headers that are never signed. Proxies and the HTTP stack rewrite them, so signing them would break
/// requests that were correct when they were sent.
const UNSIGNABLE: [&str; 9] = [
    "authorization",
    "content-type",
    "content-length",
    "user-agent",
    "presigned-expires",
    "expect",
    "x-amzn-trace-id",
    "range",
    "connection",
];
const LOWER_HEX: &[u8; 16] = b"0123456789abcdef";
const UPPER_HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Why a request cannot be signed. Messages never include a key or a secret.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SigV4Error {
    #[error("access key id is empty or not printable ASCII")]
    InvalidAccessKeyId,
    #[error("secret access key is empty")]
    EmptySecretAccessKey,
    #[error("region is empty or contains a character that cannot appear in the credential scope")]
    InvalidRegion,
    #[error("service is empty or contains a character that cannot appear in the credential scope")]
    InvalidService,
    #[error("S3 signing is not supported by this port")]
    UnsupportedService,
    #[error("HTTP method is empty or not alphabetic")]
    InvalidMethod,
    #[error("URL has no host")]
    MissingHost,
    #[error("header {0} cannot be sent: bad name or a control character in its value")]
    InvalidHeader(String),
    #[error("signing time must look like YYYYMMDDTHHMMSSZ")]
    InvalidAmzDate,
    #[error("system clock is before 1970")]
    ClockBeforeEpoch,
}

/// AWS credentials for one signing. The secret and the session token are `Secret`s, so they print as
/// `<redacted>` in `Debug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: Secret,
    pub session_token: Option<Secret>,
}

/// One request to sign. The body is the exact bytes that will be sent.
#[derive(Debug, Clone, Copy)]
pub struct SigningRequest<'a> {
    pub method: &'a str,
    pub url: &'a Url,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    pub service: &'a str,
}

/// Signs at the current time. Returns every header to send, lower-case names, sorted by name. The
/// caller sends these headers with the body.
pub fn sign_now(
    credentials: &Credentials,
    request: &SigningRequest<'_>,
) -> Result<Vec<(String, String)>, SigV4Error> {
    let amz_date = amz_date_from_unix(now_unix_seconds()?);
    sign_at(credentials, request, &amz_date)
}

/// Signs at the given `YYYYMMDDTHHMMSSZ` time. Same output as [`sign_now`].
pub fn sign_at(
    credentials: &Credentials,
    request: &SigningRequest<'_>,
    amz_date: &str,
) -> Result<Vec<(String, String)>, SigV4Error> {
    validate_credentials(credentials)?;
    validate_request(request)?;
    validate_amz_date(amz_date)?;
    let date = &amz_date[..8];

    let mut headers = normalise_headers(request.headers)?;
    // The signer always takes the host from the URL, so a caller's Host header is dropped.
    headers.remove("host");
    headers.insert("content-type".to_string(), JSON_CONTENT_TYPE.to_string());
    headers.insert(DATE_HEADER.to_string(), amz_date.to_string());
    add_session_token(&mut headers, credentials)?;

    let host = host_header(request.url)?;
    let names = signed_header_names(&headers);
    let signed_headers = names.join(";");
    let canonical = canonical_request(
        &request.method.to_ascii_uppercase(),
        &encoded_path(request.url.path()),
        &encoded_query(request.url),
        &canonical_headers(&headers, &names, &host),
        &signed_headers,
        &body_hash(&headers, request.body),
    );
    let scope = credential_scope(date, &credentials.region, request.service);
    let to_sign = string_to_sign(amz_date, &scope, &sha256_hex(canonical.as_bytes()));
    let signature = signature(
        &credentials.secret_access_key,
        date,
        &credentials.region,
        request.service,
        &to_sign,
    );
    let authorization = format!(
        "{ALGORITHM} Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        credentials.access_key_id
    );
    headers.insert("authorization".to_string(), authorization);
    Ok(headers.into_iter().collect())
}

fn now_unix_seconds() -> Result<u64, SigV4Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|_| SigV4Error::ClockBeforeEpoch)
}

fn validate_credentials(credentials: &Credentials) -> Result<(), SigV4Error> {
    // Empty keys are refused here. The TypeScript path only refuses null keys, so an empty key there
    // would sign with a value that cannot work.
    if !is_visible_ascii(&credentials.access_key_id) {
        return Err(SigV4Error::InvalidAccessKeyId);
    }
    if credentials.secret_access_key.is_empty() {
        return Err(SigV4Error::EmptySecretAccessKey);
    }
    if !is_scope_part(&credentials.region) {
        return Err(SigV4Error::InvalidRegion);
    }
    Ok(())
}

fn validate_request(request: &SigningRequest<'_>) -> Result<(), SigV4Error> {
    if request.method.is_empty() || !request.method.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(SigV4Error::InvalidMethod);
    }
    if !is_scope_part(request.service) {
        return Err(SigV4Error::InvalidService);
    }
    if request.service == "s3" {
        return Err(SigV4Error::UnsupportedService);
    }
    Ok(())
}

fn validate_amz_date(amz_date: &str) -> Result<(), SigV4Error> {
    let bytes = amz_date.as_bytes();
    let shaped = bytes.len() == 16
        && bytes.iter().enumerate().all(|(index, &byte)| match index {
            8 => byte == b'T',
            15 => byte == b'Z',
            _ => byte.is_ascii_digit(),
        });
    if shaped { Ok(()) } else { Err(SigV4Error::InvalidAmzDate) }
}

/// Lower-cases names, trims the outer whitespace of each value and joins repeated names with ", ",
/// the way the Fetch `Headers` object the TypeScript signer uses does.
fn normalise_headers(headers: &[(String, String)]) -> Result<BTreeMap<String, String>, SigV4Error> {
    let mut map = BTreeMap::new();
    for (name, value) in headers {
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(SigV4Error::InvalidHeader(name.clone()));
        }
        validate_header_value(name, value)?;
        let trimmed = value.trim_matches(is_http_space);
        match map.entry(name.to_ascii_lowercase()) {
            Entry::Occupied(mut entry) => {
                let combined: &mut String = entry.get_mut();
                combined.push_str(", ");
                combined.push_str(trimmed);
            }
            Entry::Vacant(entry) => {
                entry.insert(trimmed.to_string());
            }
        }
    }
    Ok(map)
}

fn validate_header_value(name: &str, value: &str) -> Result<(), SigV4Error> {
    if value.bytes().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
        return Err(SigV4Error::InvalidHeader(name.to_string()));
    }
    Ok(())
}

/// An empty session token is treated as no token, as in the TypeScript signer.
fn add_session_token(
    headers: &mut BTreeMap<String, String>,
    credentials: &Credentials,
) -> Result<(), SigV4Error> {
    if let Some(token) = credentials.session_token.as_ref().filter(|token| !token.is_empty()) {
        validate_header_value(SESSION_TOKEN_HEADER, token.expose())?;
        headers.insert(SESSION_TOKEN_HEADER.to_string(), token.expose().to_string());
    }
    Ok(())
}

/// The host as the URL spells it: the hostname, plus the port when it is not the scheme default.
fn host_header(url: &Url) -> Result<String, SigV4Error> {
    let host = url.host_str().ok_or(SigV4Error::MissingHost)?;
    Ok(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// `host` first, then every other header that is not unsignable, sorted by name.
fn signed_header_names(headers: &BTreeMap<String, String>) -> Vec<&str> {
    let mut names: Vec<&str> = std::iter::once("host")
        .chain(headers.keys().map(String::as_str).filter(|name| !UNSIGNABLE.contains(name)))
        .collect();
    names.sort_unstable();
    names
}

/// One `name:value` line per signed header, joined with newlines, without a trailing newline.
fn canonical_headers(headers: &BTreeMap<String, String>, names: &[&str], host: &str) -> String {
    names
        .iter()
        .map(|name| {
            let value = if *name == "host" {
                host.to_string()
            } else {
                collapse_js_space(headers.get(*name).map_or("", String::as_str))
            };
            format!("{name}:{value}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The caller's `X-Amz-Content-Sha256` is used as given when it is not empty, so an S3-style
/// `UNSIGNED-PAYLOAD` works. Otherwise the body is hashed.
fn body_hash(headers: &BTreeMap<String, String>, body: &[u8]) -> String {
    headers
        .get(BODY_HASH_HEADER)
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| sha256_hex(body))
}

/// The path with runs of `/` collapsed, then encoded once more. The URL already encodes the path once,
/// so this doubles the `%` signs, which is what the SigV4 rule for non-S3 services asks for.
fn encoded_path(path: &str) -> String {
    let mut collapsed = String::with_capacity(path.len());
    let mut after_slash = false;
    for ch in path.chars() {
        if ch == '/' && after_slash {
            continue;
        }
        after_slash = ch == '/';
        collapsed.push(ch);
    }
    uri_encode(&collapsed, true)
}

/// Query pairs decoded the way `URLSearchParams` decodes them, dropping empty names, encoded, then
/// sorted by name and then by value.
fn encoded_query(url: &Url) -> String {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, value)| (uri_encode(&name, false), uri_encode(&value, false)))
        .collect();
    pairs.sort();
    pairs.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("&")
}

/// Percent-encodes UTF-8 bytes. Unreserved characters `A-Z a-z 0-9 - _ . ~` stay, a `/` stays when
/// `keep_slash` is set, and everything else becomes `%XX` in upper case.
fn uri_encode(text: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        if is_unreserved(byte) || (keep_slash && byte == b'/') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(UPPER_HEX[usize::from(byte >> 4)]));
            out.push(char::from(UPPER_HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(LOWER_HEX[usize::from(byte >> 4)]));
        out.push(char::from(LOWER_HEX[usize::from(byte & 0x0f)]));
    }
    out
}

fn canonical_request(
    method: &str,
    path: &str,
    query: &str,
    canonical_headers: &str,
    signed_headers: &str,
    body_hash: &str,
) -> String {
    format!("{method}\n{path}\n{query}\n{canonical_headers}\n\n{signed_headers}\n{body_hash}")
}

fn credential_scope(date: &str, region: &str, service: &str) -> String {
    format!("{date}/{region}/{service}/aws4_request")
}

fn string_to_sign(amz_date: &str, scope: &str, hashed_request: &str) -> String {
    format!("{ALGORITHM}\n{amz_date}\n{scope}\n{hashed_request}")
}

/// Derives the signing key from the secret, one scope part at a time, then signs the string.
fn signature(secret: &Secret, date: &str, region: &str, service: &str, to_sign: &str) -> String {
    let mut seed = b"AWS4".to_vec();
    seed.extend_from_slice(secret.expose().as_bytes());
    let k_date = hmac_sha256(&seed, date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    hex_lower(&hmac_sha256(&k_signing, to_sign.as_bytes()))
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::sign(&key, message).as_ref().to_vec()
}

fn sha256_hex(data: &[u8]) -> String {
    hex_lower(digest::digest(&digest::SHA256, data).as_ref())
}

/// Collapses every run of JavaScript whitespace into one space, as the TypeScript `replace(/\s+/g, " ")`
/// does. The set is JavaScript's own, so it differs from Rust's `char::is_whitespace`.
fn collapse_js_space(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_run = false;
    for ch in value.chars() {
        if is_js_space(ch) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(ch);
            in_run = false;
        }
    }
    out
}

fn is_js_space(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// The characters Fetch trims from header values.
fn is_http_space(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | ' ')
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn is_visible_ascii(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic())
}

/// Region and service go into the credential scope, which is split on `/`.
fn is_scope_part(text: &str) -> bool {
    is_visible_ascii(text) && !text.contains('/')
}

/// `YYYYMMDDTHHMMSSZ` for a Unix time in seconds.
fn amz_date_from_unix(seconds: u64) -> String {
    let (year, month, day) = civil_from_days((seconds / 86_400) as i64);
    let rest = seconds % 86_400;
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date. Howard Hinnant's algorithm, which is exact for
/// the whole range the signer can see.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    const GOLDEN: &str = include_str!("../../tests/golden/sigv4.json");

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Golden {
        signing: Vec<GoldenCase>,
        amz_dates: Vec<GoldenDate>,
        sha256: GoldenSha256,
        hmac_sha256: GoldenHmac,
        uri_encodings: Vec<GoldenUri>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenCase {
        name: String,
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        body: String,
        service: String,
        time: String,
        credentials: GoldenCredentials,
        expected: GoldenExpected,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenCredentials {
        region: String,
        access_key_id: String,
        secret_access_key: String,
        session_token: Option<String>,
    }

    #[derive(Deserialize)]
    struct GoldenExpected {
        headers: BTreeMap<String, String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenDate {
        unix_seconds: u64,
        amz_date: String,
    }

    #[derive(Deserialize)]
    struct GoldenSha256 {
        empty: String,
        abc: String,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenHmac {
        key: String,
        message: String,
        hex: String,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenUri {
        input: String,
        encoded: String,
        encoded_path: String,
    }

    fn golden() -> Golden {
        serde_json::from_str(GOLDEN).expect("sigv4.json parses")
    }

    fn creds(region: &str, secret: &str) -> Credentials {
        Credentials {
            region: region.to_string(),
            access_key_id: "AKIDEXAMPLE-made-up".to_string(),
            secret_access_key: Secret::new(secret),
            session_token: None,
        }
    }

    fn request<'a>(
        url: &'a Url,
        headers: &'a [(String, String)],
        body: &'a [u8],
    ) -> SigningRequest<'a> {
        SigningRequest { method: "POST", url, headers, body, service: "bedrock" }
    }

    fn header<'a>(signed: &'a [(String, String)], name: &str) -> Option<&'a str> {
        signed.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    fn authorization_of(signed: &[(String, String)]) -> String {
        header(signed, "authorization").unwrap_or_default().to_string()
    }

    #[test]
    fn known_answers_match_the_typescript_run_with_bun() {
        let golden = golden();
        assert_eq!(golden.signing.len(), 10, "golden case count");
        for case in &golden.signing {
            let url = Url::parse(&case.url).expect("golden URL parses");
            let credentials = Credentials {
                region: case.credentials.region.clone(),
                access_key_id: case.credentials.access_key_id.clone(),
                secret_access_key: Secret::new(case.credentials.secret_access_key.clone()),
                session_token: case.credentials.session_token.clone().map(Secret::new),
            };
            let signing = SigningRequest {
                method: &case.method,
                url: &url,
                headers: &case.headers,
                body: case.body.as_bytes(),
                service: &case.service,
            };
            let amz_date = case.time.replace(['-', ':'], "");
            let signed: BTreeMap<String, String> = sign_at(&credentials, &signing, &amz_date)
                .expect("golden request signs")
                .into_iter()
                .collect();
            assert_eq!(signed, case.expected.headers, "case {}", case.name);
        }
    }

    #[test]
    fn dates_match_the_typescript_iso_conversion() {
        for date in golden().amz_dates {
            assert_eq!(amz_date_from_unix(date.unix_seconds), date.amz_date);
        }
    }

    #[test]
    fn sha256_and_hmac_match_the_typescript_run_with_bun() {
        let golden = golden();
        assert_eq!(sha256_hex(b""), golden.sha256.empty);
        assert_eq!(sha256_hex(b"abc"), golden.sha256.abc);
        let mac =
            hmac_sha256(golden.hmac_sha256.key.as_bytes(), golden.hmac_sha256.message.as_bytes());
        assert_eq!(hex_lower(&mac), golden.hmac_sha256.hex);
    }

    #[test]
    fn uri_encoding_matches_the_typescript_run_with_bun() {
        for case in golden().uri_encodings {
            assert_eq!(uri_encode(&case.input, false), case.encoded, "input {}", case.input);
            assert_eq!(uri_encode(&case.input, true), case.encoded_path, "path {}", case.input);
        }
    }

    #[test]
    fn uri_encoder_keeps_only_unreserved_and_encodes_the_rest_upper_case() {
        assert_eq!(uri_encode("AZaz09-_.~", false), "AZaz09-_.~");
        assert_eq!(uri_encode("a b/c", false), "a%20b%2Fc");
        assert_eq!(uri_encode("a b/c", true), "a%20b/c");
        assert_eq!(uri_encode("!'()*", false), "%21%27%28%29%2A");
        assert_eq!(uri_encode("é€", false), "%C3%A9%E2%82%AC");
    }

    #[test]
    fn hex_encoder_writes_lower_case_pairs() {
        assert_eq!(hex_lower(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
        assert_eq!(hex_lower(&[]), "");
    }

    #[test]
    fn path_is_collapsed_then_encoded_once_more() {
        assert_eq!(encoded_path("//a//b c/"), "/a/b%20c/");
        assert_eq!(encoded_path("/a%20b"), "/a%2520b");
        assert_eq!(encoded_path("/a%2Fb"), "/a%252Fb");
        assert_eq!(encoded_path("/"), "/");
    }

    #[test]
    fn query_is_decoded_filtered_encoded_and_sorted() {
        let url = Url::parse("https://h/x?b=2&a=1&a=0&c=%20x+y&empty=&=skipped&flag").expect("url");
        assert_eq!(encoded_query(&url), "a=0&a=1&b=2&c=%20x%20y&empty=&flag=");
        let bare = Url::parse("https://h/x").expect("url");
        assert_eq!(encoded_query(&bare), "");
    }

    #[test]
    fn canonical_request_has_the_aws_layout() {
        let text = canonical_request(
            "POST",
            "/m",
            "a=1",
            "host:h\nx-amz-date:d",
            "host;x-amz-date",
            "HASH",
        );
        assert_eq!(text, "POST\n/m\na=1\nhost:h\nx-amz-date:d\n\nhost;x-amz-date\nHASH");
    }

    #[test]
    fn string_to_sign_and_credential_scope_have_the_aws_layout() {
        assert_eq!(
            credential_scope("20260102", "us-east-1", "bedrock"),
            "20260102/us-east-1/bedrock/aws4_request"
        );
        assert_eq!(
            string_to_sign("20260102T030405Z", "20260102/us-east-1/bedrock/aws4_request", "H"),
            "AWS4-HMAC-SHA256\n20260102T030405Z\n20260102/us-east-1/bedrock/aws4_request\nH"
        );
    }

    #[test]
    fn header_values_are_trimmed_and_repeated_names_joined() {
        let input = [
            ("X-A".to_string(), " one ".to_string()),
            ("x-a".to_string(), "two\t".to_string()),
            ("X-B".to_string(), "\t three  ".to_string()),
        ];
        let map = normalise_headers(&input).expect("valid headers");
        assert_eq!(map.get("x-a").map(String::as_str), Some("one, two"));
        assert_eq!(map.get("x-b").map(String::as_str), Some("three"));
    }

    #[test]
    fn header_names_and_values_with_control_characters_are_refused() {
        let bad_name = [("bad name".to_string(), "v".to_string())];
        assert_eq!(
            normalise_headers(&bad_name),
            Err(SigV4Error::InvalidHeader("bad name".to_string()))
        );
        let bad_value = [("x-ok".to_string(), "a\r\nb".to_string())];
        assert_eq!(
            normalise_headers(&bad_value),
            Err(SigV4Error::InvalidHeader("x-ok".to_string()))
        );
    }

    #[test]
    fn signed_headers_are_host_first_then_sorted_and_skip_unsignable_names() {
        let mut map = BTreeMap::new();
        for name in ["x-z", "x-a", "user-agent", "content-type", "authorization", "x-m"] {
            map.insert(name.to_string(), "v".to_string());
        }
        assert_eq!(signed_header_names(&map), vec!["host", "x-a", "x-m", "x-z"]);
    }

    #[test]
    fn canonical_headers_collapse_js_whitespace_and_use_the_url_host() {
        let mut map = BTreeMap::new();
        map.insert("x-custom".to_string(), "a \t\u{a0} b".to_string());
        let names = signed_header_names(&map);
        assert_eq!(
            canonical_headers(&map, &names, "h.example:8443"),
            "host:h.example:8443\nx-custom:a b"
        );
    }

    #[test]
    fn collapse_uses_javascript_whitespace_rules() {
        assert_eq!(collapse_js_space("a \t b\u{a0}\u{a0}c"), "a b c");
        assert_eq!(collapse_js_space("a\u{85}b"), "a\u{85}b");
        assert_eq!(collapse_js_space("a\u{feff}b"), "a b");
    }

    #[test]
    fn body_hash_header_wins_only_when_not_empty() {
        let mut map = BTreeMap::new();
        map.insert(BODY_HASH_HEADER.to_string(), "UNSIGNED-PAYLOAD".to_string());
        assert_eq!(body_hash(&map, b"ignored"), "UNSIGNED-PAYLOAD");
        map.insert(BODY_HASH_HEADER.to_string(), String::new());
        assert_eq!(body_hash(&map, b""), sha256_hex(b""));
    }

    #[test]
    fn session_token_header_is_sent_only_when_the_token_is_not_empty() {
        let url = Url::parse("https://bedrock-runtime.test/m/converse").expect("url");
        let headers: [(String, String); 0] = [];
        let body = b"{}";
        let date = "20260102T030405Z";

        let mut none = creds("us-east-1", "made-up-secret-key");
        none.session_token = None;
        let signed = sign_at(&none, &request(&url, &headers, body), date).expect("signs");
        assert_eq!(header(&signed, SESSION_TOKEN_HEADER), None);

        let mut empty = creds("us-east-1", "made-up-secret-key");
        empty.session_token = Some(Secret::new(""));
        let signed = sign_at(&empty, &request(&url, &headers, body), date).expect("signs");
        assert_eq!(header(&signed, SESSION_TOKEN_HEADER), None);

        let mut token = creds("us-east-1", "made-up-secret-key");
        token.session_token = Some(Secret::new("made-up-token"));
        let signed = sign_at(&token, &request(&url, &headers, body), date).expect("signs");
        assert_eq!(header(&signed, SESSION_TOKEN_HEADER), Some("made-up-token"));
        assert!(authorization_of(&signed).contains("x-amz-security-token"));
    }

    #[test]
    fn authorization_has_the_scope_and_a_64_character_hex_signature() {
        let url =
            Url::parse("https://bedrock-runtime.eu-west-1.amazonaws.com/m/converse").expect("url");
        let headers: [(String, String); 0] = [];
        let signed = sign_at(
            &creds("eu-west-1", "made-up-secret-key"),
            &request(&url, &headers, b"{}"),
            "20260102T030405Z",
        )
        .expect("signs");
        let auth = authorization_of(&signed);
        let prefix = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE-made-up/20260102/eu-west-1/bedrock/aws4_request, SignedHeaders=host;x-amz-date, Signature=";
        assert!(auth.starts_with(prefix), "{auth}");
        let signature = &auth[prefix.len()..];
        assert_eq!(signature.len(), 64);
        assert!(signature.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    #[test]
    fn output_carries_content_type_json_and_drops_a_caller_host_header() {
        let url = Url::parse("https://bedrock-runtime.test/m/converse").expect("url");
        let headers = [
            ("Content-Type".to_string(), "text/plain".to_string()),
            ("Host".to_string(), "ignored.example".to_string()),
        ];
        let signed = sign_at(
            &creds("us-east-1", "made-up-secret-key"),
            &request(&url, &headers, b"{}"),
            "20260102T030405Z",
        )
        .expect("signs");
        assert_eq!(header(&signed, "content-type"), Some(JSON_CONTENT_TYPE));
        assert_eq!(header(&signed, "host"), None);
    }

    #[test]
    fn a_changed_secret_date_or_body_gives_a_different_signature() {
        let url = Url::parse("https://bedrock-runtime.test/m/converse").expect("url");
        let headers: [(String, String); 0] = [];
        let base = sign_at(
            &creds("us-east-1", "made-up-secret-key"),
            &request(&url, &headers, b"{\"a\":1}"),
            "20260102T030405Z",
        )
        .expect("signs");
        let changed_secret = sign_at(
            &creds("us-east-1", "made-up-secret-kex"),
            &request(&url, &headers, b"{\"a\":1}"),
            "20260102T030405Z",
        )
        .expect("signs");
        let changed_date = sign_at(
            &creds("us-east-1", "made-up-secret-key"),
            &request(&url, &headers, b"{\"a\":1}"),
            "20260102T030406Z",
        )
        .expect("signs");
        let changed_body = sign_at(
            &creds("us-east-1", "made-up-secret-key"),
            &request(&url, &headers, b"{\"a\":2}"),
            "20260102T030405Z",
        )
        .expect("signs");
        let auth = authorization_of(&base);
        assert_ne!(auth, authorization_of(&changed_secret));
        assert_ne!(auth, authorization_of(&changed_date));
        assert_ne!(auth, authorization_of(&changed_body));
    }

    #[test]
    fn empty_or_malformed_inputs_are_refused_before_any_signing() {
        let url = Url::parse("https://bedrock-runtime.test/m/converse").expect("url");
        let headers: [(String, String); 0] = [];
        let date = "20260102T030405Z";
        let signing = request(&url, &headers, b"{}");

        let mut no_key = creds("us-east-1", "made-up-secret-key");
        no_key.access_key_id = String::new();
        assert_eq!(sign_at(&no_key, &signing, date), Err(SigV4Error::InvalidAccessKeyId));

        let no_secret = creds("us-east-1", "");
        assert_eq!(sign_at(&no_secret, &signing, date), Err(SigV4Error::EmptySecretAccessKey));

        let no_region = creds("", "made-up-secret-key");
        assert_eq!(sign_at(&no_region, &signing, date), Err(SigV4Error::InvalidRegion));

        let slash_region = creds("us/east", "made-up-secret-key");
        assert_eq!(sign_at(&slash_region, &signing, date), Err(SigV4Error::InvalidRegion));

        let good = creds("us-east-1", "made-up-secret-key");
        assert_eq!(
            sign_at(&good, &signing, "2026-01-02T03:04:05Z"),
            Err(SigV4Error::InvalidAmzDate)
        );

        let s3 = SigningRequest { service: "s3", ..signing };
        assert_eq!(sign_at(&good, &s3, date), Err(SigV4Error::UnsupportedService));

        let empty_service = SigningRequest { service: "", ..signing };
        assert_eq!(sign_at(&good, &empty_service, date), Err(SigV4Error::InvalidService));

        let no_method = SigningRequest { method: "", ..signing };
        assert_eq!(sign_at(&good, &no_method, date), Err(SigV4Error::InvalidMethod));
    }

    #[test]
    fn debug_output_hides_the_secret_and_the_session_token() {
        let mut credentials = creds("us-east-1", "made-up-secret-key");
        credentials.session_token = Some(Secret::new("made-up-token"));
        let text = format!("{credentials:?}");
        assert!(!text.contains("made-up-secret-key"), "{text}");
        assert!(!text.contains("made-up-token"), "{text}");
    }

    #[test]
    fn signing_at_the_current_time_uses_a_well_formed_date() {
        let url = Url::parse("https://bedrock-runtime.test/m/converse").expect("url");
        let headers: [(String, String); 0] = [];
        let signed =
            sign_now(&creds("us-east-1", "made-up-secret-key"), &request(&url, &headers, b"{}"))
                .expect("signs at the current time");
        let date = header(&signed, DATE_HEADER).expect("date header");
        assert!(validate_amz_date(date).is_ok(), "{date}");
        assert!(
            authorization_of(&signed)
                .starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE-made-up/")
        );
    }
}
