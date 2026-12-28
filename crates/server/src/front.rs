//! The request chain. For each request, in the order of the TypeScript server:
//!
//! 1. `OPTIONS` answers the CORS preflight.
//! 2. The Sec-Fetch-Site rule refuses cross-site API requests.
//! 3. The Host check refuses unexpected hosts. The front applies it even with a password.
//! 4. Credentials are checked, except on the routes the TypeScript server exempts (pairing, tickets, trigger, tunnel).
//! 5. Unsafe methods need an allowed origin.
//! 6. Own routes are answered; everything else is proxied to the upstream.
//!
//! Every answer gets the CORS headers of the origin that asked.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use hyper::body::Incoming;
use hyper::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE, HeaderValue, ORIGIN, VARY,
};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use serde_json::json;

use crate::auth::{Auth, Credential};
use crate::config::ServerConfig;
use crate::cors::{is_allowed_cors_origin, is_allowed_host, is_allowed_request_origin};
use crate::info::{Identity, health_body, info_response, version_body};
use crate::proxy::Proxy;
use crate::request_site::{self, SiteHeaders};
use crate::response;
use crate::routes::{Own, match_own};
use crate::status::{State, Status};
use crate::target::{RawTarget, query_after, query_values};

pub const BROWSER_TUNNEL_PATH: &str = "/api/experimental/browser/tunnel";
pub const BROWSER_TUNNEL_TICKET_HEADER: &str = "x-yukioshi-browser-ticket";
pub const MACHINE_LINK_PATH: &str = "/api/experimental/machine/link";
pub const MACHINE_FILE_READ_PATH: &str = "/api/experimental/machine/file/read";
pub const MCP_CLIENT_PATH: &str = "/api/experimental/client-mcp";
const KEEP_ALIVE_SECONDS: u32 = 60;
const PREFLIGHT_MAX_AGE: &str = "86400";
const PREFLIGHT_METHODS: &str = "GET, HEAD, PUT, PATCH, POST, DELETE";
const EXPOSED_HEADERS: &str = "etag,vary";

/// The parts of a request the chain reads, copied out so no borrow is held across an await.
/// Not `Debug`: the raw target can carry an `auth_token`, which must never reach a log.
#[derive(Clone)]
pub struct Head {
    pub method: Method,
    /// The raw request target, as sent. Absolute-form targets keep their scheme and authority, so they are refused.
    pub raw: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub sec_fetch_site: Option<String>,
    pub sec_fetch_mode: Option<String>,
    pub authorization: Option<String>,
    pub request_headers: Option<String>,
    pub websocket: bool,
    pub browser_ticket: bool,
}

impl Head {
    pub fn from_request(request: &Request<Incoming>) -> Self {
        let headers = request.headers();
        Self {
            method: request.method().clone(),
            raw: raw_target(request),
            host: header(headers, "host"),
            origin: header(headers, ORIGIN.as_str()),
            sec_fetch_site: header(headers, "sec-fetch-site"),
            sec_fetch_mode: header(headers, "sec-fetch-mode"),
            authorization: header(headers, "authorization"),
            request_headers: header(headers, "access-control-request-headers"),
            websocket: is_websocket_upgrade(request.method(), headers),
            browser_ticket: header(headers, BROWSER_TUNNEL_TICKET_HEADER)
                .is_some_and(|v| !v.trim().is_empty()),
        }
    }

    fn site_headers(&self) -> SiteHeaders<'_> {
        SiteHeaders {
            sec_fetch_site: self.sec_fetch_site.as_deref(),
            sec_fetch_mode: self.sec_fetch_mode.as_deref(),
            origin: self.origin.as_deref(),
            host: self.host.as_deref(),
        }
    }
}

/// A header as text. Invalid bytes and repeated values are kept lossily, so a check that cannot read a value refuses it.
fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    let values: Vec<String> = headers
        .get_all(name)
        .iter()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .collect();
    if values.is_empty() { None } else { Some(values.join(", ")) }
}

fn raw_target(request: &Request<Incoming>) -> String {
    let uri = request.uri();
    if uri.scheme().is_some() || uri.authority().is_some() {
        return uri.to_string();
    }
    uri.path_and_query().map_or_else(|| uri.path().to_owned(), |value| value.as_str().to_owned())
}

/// `GET` with `Upgrade: websocket` and a `Connection` token of `upgrade`, as the TypeScript `isWebSocketUpgrade`.
fn is_websocket_upgrade(method: &Method, headers: &HeaderMap) -> bool {
    if method != Method::GET {
        return false;
    }
    let upgrade =
        header(headers, "upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let connection = header(headers, "connection").is_some_and(|value| {
        value.split(',').any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    upgrade && connection
}

/// What the chain decided for one request.
pub enum Decision {
    Respond(Response<Body>),
    Own(Own),
    Proxy,
}

/// The front: the chain, the own routes and the proxy, shared by every connection.
pub struct Front {
    config: ServerConfig,
    auth: Auth,
    status: Status,
    proxy: Proxy,
    identity: Identity,
}

impl Front {
    pub fn new(config: ServerConfig, status: Status, port: u16) -> Self {
        let auth = Auth::from_config(&config);
        let proxy = Proxy::new(config.upstream.clone());
        let identity = Identity {
            version: config.version.clone(),
            port,
            tmp: std::env::temp_dir().display().to_string(),
        };
        Self { config, auth, status, proxy, identity }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Answers one request.
    pub async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        let head = Head::from_request(&request);
        if head.method == Method::OPTIONS {
            return self.preflight(&head);
        }
        // A CONNECT would ask the front to open a tunnel to any host, so it is refused before anything else.
        if head.method == Method::CONNECT {
            return self.finish(
                response::plain(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
                None,
            );
        }
        let response = match self.decide(&head, now_ms()) {
            Decision::Respond(response) => response,
            Decision::Own(own) => self.own_response(own),
            Decision::Proxy => match RawTarget::parse(&head.raw) {
                Some(target) => self.proxy.forward(request, target).await,
                None => response::plain(StatusCode::NOT_FOUND, "Not Found"),
            },
        };
        self.finish(response, head.origin.as_deref())
    }

    /// The chain without the network: which answer a request gets, or that it is proxied.
    pub fn decide(&self, head: &Head, now: u64) -> Decision {
        if request_site::rejected(&head.raw, head.site_headers(), &self.config.cors) {
            return Decision::Respond(response::cross_site());
        }
        if self.config.strict_host && !is_allowed_host(head.host.as_deref(), &self.config.cors) {
            return Decision::Respond(refused(StatusCode::FORBIDDEN, response::HOST_FORBIDDEN));
        }
        let target = RawTarget::parse(&head.raw);
        if !self.is_exempt(head, target, now) {
            let challenge = head.sec_fetch_mode.as_deref().is_none_or(|mode| mode == "navigate");
            if !self.is_authorized(head) {
                return Decision::Respond(response::unauthorized(challenge));
            }
        }
        if !is_safe_method(&head.method)
            && !is_allowed_request_origin(
                head.origin.as_deref(),
                head.host.as_deref(),
                &self.config.cors,
            )
        {
            return Decision::Respond(refused(StatusCode::FORBIDDEN, response::ORIGIN_FORBIDDEN));
        }
        let Some(target) = target else {
            return Decision::Respond(response::plain(StatusCode::NOT_FOUND, "Not Found"));
        };
        match match_own(&head.method, target.path) {
            Some(own) => Decision::Own(own),
            None => Decision::Proxy,
        }
    }

    fn is_authorized(&self, head: &Head) -> bool {
        match credential(head) {
            Some(credential) => self.auth.authorized(&credential),
            None => false,
        }
    }

    /// Routes that pass without the password, as the TypeScript dispatch exempts them. Each one's own check still runs
    /// upstream, or here for machine file tickets. Only a ready service exempts, except for pairing links.
    fn is_exempt(&self, head: &Head, target: Option<RawTarget<'_>>, now: u64) -> bool {
        let Some(target) = target else {
            return false;
        };
        if is_pairing_path(target.path) {
            return true;
        }
        if self.status.get() != State::Ready {
            return false;
        }
        self.is_ticket_route(head, target, now)
            || (head.method == Method::POST && target.path == "/trigger")
            || (target.path == BROWSER_TUNNEL_PATH && head.websocket && head.browser_ticket)
            || (target.path == MACHINE_LINK_PATH && head.websocket && self.config.machines)
    }

    /// Routes whose single `ticket` parameter is checked by their handler. Machine file reads are verified here.
    fn is_ticket_route(&self, head: &Head, target: RawTarget<'_>, now: u64) -> bool {
        let ticket = target.single_query_value("ticket");
        let is_get = head.method == Method::GET;
        if is_get && ticket.is_some() && is_connect_path(target.path) {
            return true;
        }
        if is_get && target.path == MCP_CLIENT_PATH && ticket.is_some() {
            return true;
        }
        if (head.method == Method::GET || head.method == Method::HEAD)
            && target.path == MACHINE_FILE_READ_PATH
        {
            return match (ticket, target.single_query_value("path")) {
                (Some(ticket), Some(path)) => self.auth.verify_file_ticket(&ticket, &path, now),
                _ => false,
            };
        }
        false
    }

    fn own_response(&self, own: Own) -> Response<Body> {
        match own {
            Own::Info => {
                let (status, retry, body) = info_response(self.status.get(), &self.identity);
                let mut response = response::json(status, &body);
                if retry {
                    response.headers_mut().insert("retry-after", HeaderValue::from_static("1"));
                }
                response
            }
            Own::Health => response::json(StatusCode::OK, &health_body(&self.config.version)),
            Own::Version => response::json(StatusCode::OK, &version_body(&self.config.version)),
        }
    }

    /// The `OPTIONS` answer. It names the origin, the methods and the requested headers, and it is cached for a day.
    fn preflight(&self, head: &Head) -> Response<Body> {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        let headers = response.headers_mut();
        headers.insert(ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static(PREFLIGHT_METHODS));
        match head.request_headers.as_deref().filter(|value| !value.is_empty()) {
            Some(requested) => {
                headers.append(VARY, HeaderValue::from_static("Access-Control-Request-Headers"));
                insert_value(headers, ACCESS_CONTROL_ALLOW_HEADERS.as_str(), requested);
            }
            None => {
                headers.insert(ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static(""));
            }
        }
        headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static(PREFLIGHT_MAX_AGE));
        self.finish(response, head.origin.as_deref())
    }

    /// Adds the CORS headers for the origin and the keep-alive hint to every answer.
    fn finish(&self, mut response: Response<Body>, origin: Option<&str>) -> Response<Body> {
        let headers = response.headers_mut();
        add_allowed_origin(headers, origin, &self.config.cors);
        headers.insert(ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static(EXPOSED_HEADERS));
        headers.insert(
            "keep-alive",
            HeaderValue::from_str(&format!("timeout={KEEP_ALIVE_SECONDS}"))
                .unwrap_or(HeaderValue::from_static("timeout=60")),
        );
        response
    }
}

fn refused(status: StatusCode, message: &str) -> Response<Body> {
    response::json(status, &json!({ "error": message }))
}

/// The credential a request presents: `auth_token` in the query first, then the Basic header.
fn credential(head: &Head) -> Option<Credential> {
    let token = query_values(query_after(&head.raw), "auth_token")
        .into_iter()
        .next()
        .filter(|value| !value.is_empty());
    if let Some(token) = token {
        return Credential::from_base64(&token);
    }
    let authorization = head.authorization.as_deref()?;
    let (scheme, encoded) = authorization.split_once(|c: char| c.is_ascii_whitespace())?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let encoded = encoded.trim_start();
    if encoded.is_empty() {
        return None;
    }
    Credential::from_base64(encoded)
}

fn is_safe_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// `/auth/connect/<code>`, the pairing link that redeems a code.
fn is_pairing_path(path: &str) -> bool {
    single_segment_after(path, "/auth/connect/")
}

/// `/api/pty/<id>/connect` and `/api/experimental/persistent-pty/<id>/connect`.
fn is_connect_path(path: &str) -> bool {
    let pty =
        path.strip_prefix("/api/pty/").is_some_and(|rest| single_segment_before(rest, "/connect"));
    let persistent = path
        .strip_prefix("/api/experimental/persistent-pty/")
        .is_some_and(|rest| single_segment_before(rest, "/connect"));
    pty || persistent
}

fn single_segment_after(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|segment| !segment.is_empty() && !segment.contains('/'))
}

fn single_segment_before(rest: &str, suffix: &str) -> bool {
    rest.strip_suffix(suffix).is_some_and(|segment| !segment.is_empty() && !segment.contains('/'))
}

/// Writes `Access-Control-Allow-Origin` and `Vary: Origin` when the origin is present and allowed.
fn add_allowed_origin(headers: &mut HeaderMap, origin: Option<&str>, cors: &[String]) {
    let Some(origin) = origin.filter(|value| !value.is_empty()) else {
        return;
    };
    if !is_allowed_cors_origin(Some(origin), cors) {
        return;
    }
    insert_value(headers, ACCESS_CONTROL_ALLOW_ORIGIN.as_str(), origin);
    headers.append(VARY, HeaderValue::from_static("Origin"));
}

/// Sets a header from text, dropping it if the text is not a valid header value.
fn insert_value(headers: &mut HeaderMap, name: &str, value: &str) {
    let parsed = HeaderValue::from_str(value)
        .ok()
        .zip(hyper::header::HeaderName::from_bytes(name.as_bytes()).ok());
    if let Some((value, name)) = parsed {
        headers.insert(name, value);
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}
