//! Sends one model request over HTTP and hands its events to the caller as they are decoded.
//!
//! The request is built from the protocol's body and headers, the model's endpoint, and the
//! request's own `http` settings, which win. A failed status becomes a classified error; a
//! stream that ends before its finish event is an incomplete stream.

use std::future::Future;
use std::sync::Once;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client as Http, Response, Url};
use serde_json::{Map, Value};
use tokio::sync::mpsc;

use crate::error::{AiError, ErrorKind};
use crate::event::Event;
use crate::protocol::{Compiled, Decoder, Protocol, compile};
use crate::shared::{merge_json, merge_objects};
use crate::types::{HttpOptions, JsonObject, Model, Request};

use super::errors::{FailedResponse, failed_response, normalize_headers, now_unix_ms};
use super::secret::{REDACTED, Secret};
use super::sse::{SseDecoder, SseFilter};

/// The longest wait for response headers when the request sets none.
pub const DEFAULT_HEADERS_TIMEOUT: Duration = Duration::from_secs(300);

/// The longest silence between body chunks when the request sets none.
pub const DEFAULT_CHUNK_TIMEOUT: Duration = Duration::from_secs(900);

/// Largest integer a JavaScript number holds exactly; a larger limit is clamped to it.
const MAX_SAFE_MS: f64 = 9_007_199_254_740_991.0;
const TIMEOUT_KEYS: [&str; 3] = ["total", "headers", "chunk"];
const DURATION_UNITS: [(&str, f64); 8] = [
    ("weeks", 604_800_000.0),
    ("days", 86_400_000.0),
    ("hours", 3_600_000.0),
    ("minutes", 60_000.0),
    ("seconds", 1_000.0),
    ("milliseconds", 1.0),
    ("microseconds", 0.001),
    ("nanoseconds", 0.000_001),
];

/// The time limits of one request. `None` means no limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeouts {
    /// The whole request, from send until the body completes.
    pub total: Option<Duration>,
    /// Until response headers arrive.
    pub headers: Option<Duration>,
    /// Between body chunks.
    pub chunk: Option<Duration>,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            total: None,
            headers: Some(DEFAULT_HEADERS_TIMEOUT),
            chunk: Some(DEFAULT_CHUNK_TIMEOUT),
        }
    }
}

/// How a request proves who it is.
#[derive(Debug, Clone)]
pub enum Auth {
    /// No credential is sent.
    None,
    /// `header: prefix + key`; a later header of the same name replaces it.
    Key { header: String, prefix: String, key: Secret },
}

impl Auth {
    /// `Authorization: Bearer <key>`.
    pub fn bearer(key: Secret) -> Self {
        Self::custom("authorization", "Bearer ", key)
    }

    /// `<name>: <key>`, such as `x-api-key` or `x-goog-api-key`.
    pub fn header(name: &str, key: Secret) -> Self {
        Self::custom(name, "", key)
    }

    /// `<name>: <prefix><key>` for any other scheme.
    pub fn custom(name: &str, prefix: &str, key: Secret) -> Self {
        Self::Key { header: name.to_owned(), prefix: prefix.to_owned(), key }
    }

    /// Sets the credential header. An empty or placeholder key fails as an authentication error,
    /// before any request is sent.
    fn apply(&self, headers: &mut HeaderMap) -> Result<(), AiError> {
        let Self::Key { header, prefix, key } = self else {
            return Ok(());
        };
        check_key(key)?;
        insert(headers, header, &format!("{prefix}{}", key.expose()))
    }
}

fn check_key(key: &Secret) -> Result<(), AiError> {
    if key.is_empty() {
        return Err(authentication("Missing auth credential: apiKey".to_owned()));
    }
    if key.is_placeholder() {
        let message = format!("The API key is the \"{REDACTED}\" placeholder a printed key leaves");
        return Err(authentication(message));
    }
    Ok(())
}

fn authentication(message: String) -> AiError {
    AiError::new(ErrorKind::Authentication, message)
}

/// One request to make: its protocol, the request, and how it authenticates.
pub struct Call<'a> {
    pub protocol: &'a dyn Protocol,
    pub request: Request,
    pub auth: Auth,
}

/// Sends calls; holds one connection pool for all of them.
#[derive(Clone)]
pub struct Client {
    http: Http,
}

impl Client {
    /// A client that verifies certificates with the built-in roots and the ring provider.
    pub fn new() -> Result<Self, AiError> {
        install_crypto_provider();
        let http = Http::builder().tls_backend_rustls().build().map_err(|error| {
            AiError::new(ErrorKind::Network, format!("HTTP client could not start: {error}"))
        })?;
        Ok(Self { http })
    }

    /// Sends `call` and passes each event to `events` as it is decoded. Dropping the returned
    /// future aborts the request; a `cancelled` future that finishes does the same and fails
    /// with [`ErrorKind::Cancelled`].
    pub async fn stream<C>(
        &self,
        call: Call<'_>,
        events: &mpsc::Sender<Event>,
        cancelled: C,
    ) -> Result<(), AiError>
    where
        C: Future<Output = ()>,
    {
        tokio::pin!(cancelled);
        tokio::select! {
            biased;
            () = &mut cancelled => Err(cancelled_error()),
            result = self.run(call, events) => result,
        }
    }

    async fn run(&self, call: Call<'_>, events: &mpsc::Sender<Event>) -> Result<(), AiError> {
        let started = Instant::now();
        let plan = Plan::new(call)?;
        let response = self.post(&plan).await?;
        let status = response.status().as_u16();
        if status >= 400 {
            return Err(read_failure(&plan, response, status).await);
        }
        let body = BodyReader::new(response, &plan.timeouts, started);
        let decoder = plan.decoder();
        EventPump::new(decoder, events, plan.keeps_done).drive(body).await
    }

    /// Posts the request; the header limit covers the wait for the response headers.
    async fn post(&self, plan: &Plan<'_>) -> Result<Response, AiError> {
        let limit = headers_limit(&plan.timeouts);
        let request = self
            .http
            .post(plan.url.clone())
            .headers(plan.headers.clone())
            .body(plan.body.clone())
            .send();
        match bounded(limit, request).await {
            None => Err(headers_timeout()),
            Some(Err(error)) => Err(transport_error(error)),
            Some(Ok(response)) => Ok(response),
        }
    }
}

/// Installs the ring provider once. An already installed provider is kept: either one works.
// The deprecation is about post-quantum key exchange, which this client does not ask for.
#[allow(deprecated)]
fn install_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// What a call sends: the URL, headers and body, and the protocol that reads the answer.
struct Plan<'a> {
    protocol: &'a dyn Protocol,
    request: Request,
    url: Url,
    headers: HeaderMap,
    body: Vec<u8>,
    timeouts: Timeouts,
    keeps_done: bool,
}

impl<'a> Plan<'a> {
    /// Builds the request in the order the TypeScript transport does: the compiled body, the
    /// protocol headers, the request's headers, then the credential, which wins over them.
    fn new(call: Call<'a>) -> Result<Self, AiError> {
        let Call { protocol, request, auth } = call;
        let http = effective_http(&request);
        let timeouts = parse_timeouts(http.timeout.as_ref())?;
        let url = build_url(&request.model, &http)?;
        let Compiled { request, body } = compile(protocol, request)?;
        let body = encode_body(body, http.body.as_ref(), http.encoding.as_deref())?;
        let mut headers = HeaderMap::new();
        for (name, value) in protocol.headers(&request) {
            insert(&mut headers, &name, &value)?;
        }
        add_object(&mut headers, http.headers.as_ref())?;
        auth.apply(&mut headers)?;
        insert(&mut headers, CONTENT_TYPE.as_str(), "application/json")?;
        Ok(Self {
            protocol,
            request,
            url,
            headers,
            body,
            timeouts,
            keeps_done: protocol.keeps_done(),
        })
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        self.protocol.decoder(&self.request)
    }
}

/// The model's `http` settings with the request's own settings laid over them.
pub fn effective_http(request: &Request) -> HttpOptions {
    let model =
        request.model.options.as_ref().and_then(|options| options.http.clone()).unwrap_or_default();
    let call = request.http.clone().unwrap_or_default();
    HttpOptions {
        headers: merge_objects_opt(model.headers, call.headers),
        query: merge_objects_opt(model.query, call.query),
        body: merge_objects_opt(model.body, call.body),
        timeout: merge_timeouts(model.timeout, call.timeout),
        encoding: call.encoding.or(model.encoding),
    }
}

fn merge_objects_opt(base: Option<JsonObject>, over: Option<JsonObject>) -> Option<JsonObject> {
    match (base, over) {
        (base, None) => base,
        (None, over) => over,
        (Some(mut base), Some(over)) => {
            merge_objects(&mut base, over);
            Some(base)
        }
    }
}

/// Timeouts merge phase by phase: a later value replaces only the phases it sets.
fn merge_timeouts(base: Option<Value>, over: Option<Value>) -> Option<Value> {
    match (base.map(timeout_config), over.map(timeout_config)) {
        (base, None) => base.map(Value::Object),
        (None, over) => over.map(Value::Object),
        (Some(mut base), Some(over)) => {
            base.extend(over);
            Some(Value::Object(base))
        }
    }
}

/// A timeout setting as its per-phase object: a plain value is the whole-request limit.
fn timeout_config(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) if is_config(&map) => map,
        other => Map::from_iter([("total".to_owned(), other)]),
    }
}

fn is_config(map: &Map<String, Value>) -> bool {
    map.keys().all(|key| TIMEOUT_KEYS.contains(&key.as_str()))
}

fn add_object(headers: &mut HeaderMap, values: Option<&JsonObject>) -> Result<(), AiError> {
    for (name, value) in values.into_iter().flatten() {
        let text = value.as_str().ok_or_else(|| {
            AiError::invalid_request(format!("http.headers.{name} must be a string"))
        })?;
        insert(headers, name, text)?;
    }
    Ok(())
}

fn insert(headers: &mut HeaderMap, name: &str, value: &str) -> Result<(), AiError> {
    let name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| AiError::invalid_request(format!("Invalid header name: {name}")))?;
    let value = HeaderValue::from_str(value)
        .map_err(|_| AiError::invalid_request(format!("Invalid value for header {name}")))?;
    headers.insert(name, value);
    Ok(())
}

/// The URL: the model's base and path, the model's query, then the request's query over it.
pub fn build_url(model: &Model, http: &HttpOptions) -> Result<Url, AiError> {
    let base = model
        .base_url
        .as_deref()
        .ok_or_else(|| AiError::invalid_request(format!("{} needs a baseURL", model.route())))?;
    let path = model.path.as_deref().unwrap_or_default();
    let text = format!("{}{path}", base.trim_end_matches('/'));
    let mut url = Url::parse(&text)
        .map_err(|_| AiError::invalid_request(format!("Invalid request URL: {text}")))?;
    apply_query(&mut url, model.query.as_ref())?;
    apply_query(&mut url, http.query.as_ref())?;
    Ok(url)
}

/// Sets each query key: a string once, a list of strings as repeated parameters.
fn apply_query(url: &mut Url, query: Option<&JsonObject>) -> Result<(), AiError> {
    for (key, value) in query.into_iter().flatten() {
        let values = query_values(key, value)?;
        let mut pairs: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(name, _)| name != key)
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        pairs.extend(values.into_iter().map(|item| (key.clone(), item)));
        if pairs.is_empty() {
            url.set_query(None);
        } else {
            url.query_pairs_mut().clear().extend_pairs(pairs);
        }
    }
    Ok(())
}

fn query_values(key: &str, value: &Value) -> Result<Vec<String>, AiError> {
    let invalid = || {
        AiError::invalid_request(format!("http.query.{key} must be a string or a list of strings"))
    };
    match value {
        Value::String(text) => Ok(vec![text.clone()]),
        Value::Array(items) => {
            items.iter().map(|item| item.as_str().map(str::to_owned).ok_or_else(invalid)).collect()
        }
        _ => Err(invalid()),
    }
}

/// The body bytes: the protocol's body with `http.body` laid over it, encoded as JSON.
fn encode_body(
    body: Value,
    overlay: Option<&JsonObject>,
    encoding: Option<&str>,
) -> Result<Vec<u8>, AiError> {
    if let Some(encoding) = encoding.filter(|name| *name != "none") {
        return Err(AiError::invalid_request(format!("http.encoding {encoding} is not supported")));
    }
    let body = match overlay {
        None => body,
        Some(overlay) => overlay_body(body, overlay)?,
    };
    serde_json::to_vec(&body)
        .map_err(|error| AiError::invalid_request(format!("Request body is not JSON: {error}")))
}

fn overlay_body(mut body: Value, overlay: &JsonObject) -> Result<Value, AiError> {
    if !body.is_object() {
        return Err(AiError::invalid_request(
            "http.body can only overlay JSON object request bodies",
        ));
    }
    merge_json(&mut body, Value::Object(overlay.clone()));
    Ok(body)
}

/// The phase limits of a timeout setting, with the defaults filled in.
pub fn parse_timeouts(value: Option<&Value>) -> Result<Timeouts, AiError> {
    let Some(value) = value else {
        return Ok(Timeouts::default());
    };
    let config = timeout_config(value.clone());
    let total = phase(config.get("total"), None)?.filter(|limit| !limit.is_zero());
    let headers = phase(config.get("headers"), Some(DEFAULT_HEADERS_TIMEOUT))?;
    let chunk = phase(config.get("chunk"), Some(DEFAULT_CHUNK_TIMEOUT))?;
    Ok(Timeouts { total, headers, chunk })
}

/// One phase: unset takes the default, `false` disables it, otherwise milliseconds or a
/// duration object.
fn phase(value: Option<&Value>, default: Option<Duration>) -> Result<Option<Duration>, AiError> {
    match value {
        None => Ok(default),
        Some(Value::Bool(false)) => Ok(None),
        Some(Value::Number(number)) => {
            number.as_f64().and_then(millis).map(Some).ok_or_else(invalid_timeout)
        }
        Some(Value::Object(map)) => duration_object(map).map(Some).ok_or_else(invalid_timeout),
        Some(_) => Err(invalid_timeout()),
    }
}

fn invalid_timeout() -> AiError {
    AiError::invalid_request("http.timeout is not a valid timeout")
}

fn millis(value: f64) -> Option<Duration> {
    (value.is_finite() && value >= 0.0)
        .then(|| Duration::from_secs_f64(value.min(MAX_SAFE_MS) / 1000.0))
}

/// `{ seconds: 30, milliseconds: 500 }`: the sum of its units.
fn duration_object(map: &Map<String, Value>) -> Option<Duration> {
    if map.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for (key, value) in map {
        let factor = DURATION_UNITS.iter().find(|(unit, _)| unit == key)?.1;
        let amount = value.as_f64().filter(|amount| amount.is_finite() && *amount >= 0.0)?;
        total += amount * factor;
    }
    millis(total)
}

/// The header wait ends at the earlier of its own limit and the whole-request deadline.
fn headers_limit(timeouts: &Timeouts) -> Option<Duration> {
    match (timeouts.headers, timeouts.total) {
        (Some(headers), Some(total)) => Some(headers.min(total)),
        (headers, None) => headers,
        (None, total) => total,
    }
}

/// Runs `future` for at most `limit`; `None` when the limit elapsed first.
async fn bounded<F: Future>(limit: Option<Duration>, future: F) -> Option<F::Output> {
    match limit {
        Some(limit) => tokio::time::timeout(limit, future).await.ok(),
        None => Some(future.await),
    }
}

fn headers_timeout() -> AiError {
    AiError::new(ErrorKind::Timeout, "Timed out waiting for response headers")
}

fn cancelled_error() -> AiError {
    AiError::new(ErrorKind::Cancelled, "Request was cancelled")
}

/// A connection failure. The URL is left out: it can carry a key in its query.
fn transport_error(error: reqwest::Error) -> AiError {
    let kind = if error.is_timeout() { ErrorKind::Timeout } else { ErrorKind::Network };
    AiError::new(kind, error.without_url().to_string())
}

/// Reads an error body and classifies the failed response. A body that cannot be read leaves
/// the message to the status alone.
async fn read_failure(plan: &Plan<'_>, response: Response, status: u16) -> AiError {
    let headers = normalize_headers(
        response
            .headers()
            .iter()
            .filter_map(|(name, value)| value.to_str().ok().map(|value| (name.as_str(), value))),
    );
    let body = BodyReader::new(response, &plan.timeouts, Instant::now()).collect_text().await.ok();
    let failure = FailedResponse {
        method: "POST",
        url: plan.url.as_str(),
        status,
        headers: &headers,
        body: body.as_deref(),
        now_unix_ms: now_unix_ms(),
    };
    failed_response(&failure)
}

/// Reads a response body chunk by chunk, under the chunk and whole-request limits.
struct BodyReader {
    response: Response,
    timeouts: Timeouts,
    deadline: Option<Instant>,
}

impl BodyReader {
    fn new(response: Response, timeouts: &Timeouts, started: Instant) -> Self {
        Self {
            response,
            timeouts: timeouts.clone(),
            deadline: timeouts.total.map(|total| started + total),
        }
    }

    /// The next chunk: `Ok(None)` at the end, or the reason the body stopped.
    async fn next_chunk(&mut self) -> Result<Option<impl AsRef<[u8]>>, AiError> {
        let (limit, reason) = self.limit();
        match bounded(limit, self.response.chunk()).await {
            None => Err(body_timeout(reason, &self.timeouts)),
            Some(Ok(chunk)) => Ok(chunk),
            Some(Err(error)) => Err(connection_lost(error)),
        }
    }

    /// The wait for the next chunk, and which limit it is: the chunk limit, or the time left.
    fn limit(&self) -> (Option<Duration>, BodyLimit) {
        let left = self.deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        match (self.timeouts.chunk, left) {
            (Some(chunk), Some(left)) if left < chunk => (Some(left), BodyLimit::Total),
            (Some(chunk), _) => (Some(chunk), BodyLimit::Chunk),
            (None, Some(left)) => (Some(left), BodyLimit::Total),
            (None, None) => (None, BodyLimit::Chunk),
        }
    }

    async fn collect_text(mut self) -> Result<String, AiError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            bytes.extend_from_slice(chunk.as_ref());
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// The deadline elapsed while waiting for a chunk: the chunk limit, or the whole request.
#[derive(Clone, Copy)]
enum BodyLimit {
    Chunk,
    Total,
}

fn body_timeout(reason: BodyLimit, timeouts: &Timeouts) -> AiError {
    match (reason, timeouts.chunk) {
        (BodyLimit::Chunk, Some(chunk)) => AiError::new(ErrorKind::Timeout, stall_message(chunk)),
        _ => AiError::new(ErrorKind::Timeout, "Timed out waiting for the response to complete"),
    }
}

/// The message a stalled stream gives; it names the setting to raise.
pub fn stall_message(chunk: Duration) -> String {
    format!(
        "Provider stream stalled: no data for {}ms (raise the provider's chunkTimeout setting to wait longer)",
        chunk.as_millis()
    )
}

fn connection_lost(error: reqwest::Error) -> AiError {
    let detail = error.without_url().to_string();
    AiError::new(
        ErrorKind::Network,
        format!("Connection lost while reading the response: {detail}"),
    )
}

/// Turns the body's bytes into SSE payloads, the payloads into protocol events, and forwards the
/// events. The answer must end with a finish event.
struct EventPump<'a> {
    sse: SseDecoder,
    decoder: Box<dyn Decoder>,
    events: &'a mpsc::Sender<Event>,
    finished: bool,
}

impl<'a> EventPump<'a> {
    fn new(decoder: Box<dyn Decoder>, events: &'a mpsc::Sender<Event>, keeps_done: bool) -> Self {
        let filter = SseFilter { keep_done: keeps_done, events: None };
        Self { sse: SseDecoder::new(filter), decoder, events, finished: false }
    }

    async fn drive(mut self, mut body: BodyReader) -> Result<(), AiError> {
        let mut payloads = Vec::new();
        while let Some(chunk) = body.next_chunk().await? {
            self.sse
                .feed(chunk.as_ref(), &mut payloads)
                .map_err(|error| AiError::invalid_output(error.to_string(), None))?;
            if self.push_all(std::mem::take(&mut payloads)).await? {
                break;
            }
        }
        self.halt().await?;
        if self.finished {
            Ok(())
        } else {
            Err(AiError::new(
                ErrorKind::IncompleteStream,
                "The provider response ended unexpectedly.",
            ))
        }
    }

    /// Pushes the payloads to the decoder, stopping once the answer is complete.
    async fn push_all(&mut self, payloads: Vec<String>) -> Result<bool, AiError> {
        for payload in payloads {
            let mut out = Vec::new();
            self.decoder.push(&payload, &mut out)?;
            self.emit(out).await?;
            if self.decoder.done() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn halt(&mut self) -> Result<(), AiError> {
        let mut out = Vec::new();
        self.decoder.halt(&mut out)?;
        self.emit(out).await
    }

    /// Sends events in order. Nothing but raw frames may follow the finish event.
    async fn emit(&mut self, out: Vec<Event>) -> Result<(), AiError> {
        for event in out {
            if self.finished && !matches!(event, Event::Raw { .. }) {
                return Err(after_finish(&event));
            }
            if matches!(event, Event::Finish { .. }) {
                self.finished = true;
            }
            self.events.send(event).await.map_err(|_| cancelled_error())?;
        }
        Ok(())
    }
}

fn after_finish(event: &Event) -> AiError {
    let tag = serde_json::to_value(event)
        .ok()
        .and_then(|value| value.get("type").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    AiError::invalid_output(format!("Provider emitted {tag} after the terminal event"), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_five_minutes_for_headers_and_fifteen_between_chunks() {
        assert_eq!(parse_timeouts(None).ok(), Some(Timeouts::default()));
        assert_eq!(Timeouts::default().headers, Some(Duration::from_secs(300)));
        assert_eq!(Timeouts::default().chunk, Some(Duration::from_secs(900)));
    }

    #[test]
    fn zero_total_means_no_limit_and_false_disables_a_phase() {
        let zero = parse_timeouts(Some(&serde_json::json!(0))).ok();
        assert_eq!(zero.map(|t| t.total), Some(None));
        let headers_off = parse_timeouts(Some(&serde_json::json!({"headers": false}))).ok();
        assert_eq!(headers_off.map(|t| t.headers), Some(None));
    }

    #[test]
    fn rejects_negative_and_unknown_timeouts() {
        assert!(parse_timeouts(Some(&serde_json::json!(-5))).is_err());
        assert!(parse_timeouts(Some(&serde_json::json!({"unknown": 100}))).is_err());
        assert!(parse_timeouts(Some(&Value::Null)).is_err());
    }

    #[test]
    fn duration_objects_are_summed() {
        let parsed = parse_timeouts(Some(&serde_json::json!({"seconds": 30}))).ok();
        assert_eq!(parsed.map(|t| t.total), Some(Some(Duration::from_secs(30))));
    }

    #[test]
    fn timeouts_merge_phase_by_phase() {
        let base = Some(serde_json::json!({"total": 5000, "headers": 1000, "chunk": 2000}));
        let merged = merge_timeouts(base, Some(serde_json::json!({"chunk": false})));
        let merged = merged.and_then(|value| parse_timeouts(Some(&value)).ok());
        assert_eq!(
            merged.map(|t| (t.headers, t.chunk)),
            Some((Some(Duration::from_secs(1)), None))
        );
    }

    #[test]
    fn bearer_auth_rejects_empty_and_placeholder_keys() {
        let mut headers = HeaderMap::new();
        assert!(Auth::bearer(Secret::new("")).apply(&mut headers).is_err());
        assert!(Auth::bearer(Secret::new(REDACTED)).apply(&mut headers).is_err());
        assert!(Auth::bearer(Secret::new("sk-1")).apply(&mut headers).is_ok());
        assert_eq!(headers.get("authorization").and_then(|v| v.to_str().ok()), Some("Bearer sk-1"));
    }

    #[test]
    fn stall_message_names_the_setting() {
        assert_eq!(
            stall_message(Duration::from_millis(60_000)),
            "Provider stream stalled: no data for 60000ms (raise the provider's chunkTimeout setting to wait longer)"
        );
    }
}
