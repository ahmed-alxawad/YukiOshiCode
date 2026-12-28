//! Forwards requests to the one upstream service, streaming both bodies, and passes WebSocket upgrades through.
//!
//! The connect target is fixed by the upstream address the front was started with. A request can change its path
//! and headers, never where the connection goes: the URI is rebuilt from the port alone.

use axum::body::Body;
use hyper::body::Incoming;
use hyper::header::{CONNECTION, HeaderMap, HeaderValue, UPGRADE};
use hyper::upgrade::OnUpgrade;
use hyper::{Method, Request, Response, StatusCode, Uri, Version};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};

use crate::config::Upstream;
use crate::response;
use crate::target::RawTarget;

/// Headers that belong to one connection and are never forwarded, as RFC 9110 lists them.
const HOP_BY_HOP: &[&str] = &[
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
];

/// The client that carries requests to the upstream.
#[derive(Clone)]
pub struct Proxy {
    client: Client<HttpConnector, Body>,
    upstream: Upstream,
}

impl Proxy {
    pub fn new(upstream: Upstream) -> Self {
        let client = Client::builder(TokioExecutor::new()).build_http();
        Self { client, upstream }
    }

    /// Sends the request on and returns the upstream's answer. Bodies are streamed, not buffered.
    pub async fn forward(
        &self,
        mut request: Request<Incoming>,
        target: RawTarget<'_>,
    ) -> Response<Body> {
        let upgrade = UpgradeRequest::of(request.headers());
        if upgrade.is_unsupported() {
            return response::plain(StatusCode::BAD_REQUEST, "Unsupported upgrade");
        }
        if request.method() == Method::CONNECT {
            return response::plain(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let client_upgrade = upgrade.is_websocket().then(|| hyper::upgrade::on(&mut request));
        let (parts, body) = request.into_parts();
        let Some(uri) = self.upstream_uri(target) else {
            return response::plain(StatusCode::BAD_REQUEST, "Bad request");
        };
        let mut outgoing = Request::new(Body::new(body));
        *outgoing.method_mut() = parts.method;
        *outgoing.uri_mut() = uri;
        *outgoing.version_mut() = Version::HTTP_11;
        copy_request_headers(&parts.headers, outgoing.headers_mut(), upgrade.is_websocket());
        match self.client.request(outgoing).await {
            Ok(answer) => answer_from_upstream(answer, client_upgrade).await,
            Err(_) => response::unavailable(),
        }
    }

    /// The upstream URI, built from the fixed authority and the target's path and query.
    fn upstream_uri(&self, target: RawTarget<'_>) -> Option<Uri> {
        let path_and_query = match target.query {
            "" => target.path.to_owned(),
            query => format!("{}?{}", target.path, query),
        };
        Uri::builder()
            .scheme("http")
            .authority(self.upstream.authority())
            .path_and_query(path_and_query)
            .build()
            .ok()
    }
}

/// What the request asks of the connection: a WebSocket upgrade, some other upgrade, or nothing.
struct UpgradeRequest {
    asked: bool,
    websocket: bool,
}

impl UpgradeRequest {
    fn of(headers: &HeaderMap) -> Self {
        let asked =
            headers.contains_key(UPGRADE) && connection_tokens(headers).any(|t| t == "upgrade");
        let websocket = asked
            && headers
                .get(UPGRADE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
        Self { asked, websocket }
    }

    /// An upgrade to anything but WebSocket is refused, so the proxy carries only the protocols it knows.
    fn is_unsupported(&self) -> bool {
        self.asked && !self.websocket
    }

    fn is_websocket(&self) -> bool {
        self.websocket
    }
}

/// The tokens of the `Connection` header, lower-cased.
fn connection_tokens(headers: &HeaderMap) -> impl Iterator<Item = String> + '_ {
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
}

/// Header names the `Connection` header lists, which are hop-by-hop too. `upgrade` is kept when an upgrade is relayed.
fn listed_names(headers: &HeaderMap, keep_upgrade: bool) -> Vec<String> {
    connection_tokens(headers).filter(|token| !(keep_upgrade && token == "upgrade")).collect()
}

/// Copies the request headers that may cross the proxy. `Host` and `Authorization` pass unchanged: the upstream
/// checks the same password and origin rules, and must see what the client sent.
fn copy_request_headers(from: &HeaderMap, to: &mut HeaderMap, keep_upgrade: bool) {
    let listed = listed_names(from, keep_upgrade);
    for (name, value) in from {
        let key = name.as_str();
        if key == "connection"
            || HOP_BY_HOP.contains(&key)
            || listed.iter().any(|token| token == key)
        {
            continue;
        }
        if key == "upgrade" && !keep_upgrade {
            continue;
        }
        to.append(name.clone(), value.clone());
    }
    if keep_upgrade {
        to.insert(CONNECTION, HeaderValue::from_static("upgrade"));
    }
}

/// Copies the upstream's answer headers, leaving out connection-level headers and the upstream's own CORS headers,
/// which the front sets itself.
fn copy_response_headers(from: &HeaderMap, to: &mut HeaderMap, keep_upgrade: bool) {
    let listed = listed_names(from, keep_upgrade);
    for (name, value) in from {
        let key = name.as_str();
        if key.starts_with("access-control-") || listed.iter().any(|token| token == key) {
            continue;
        }
        if key == "connection" || HOP_BY_HOP.contains(&key) || (key == "upgrade" && !keep_upgrade) {
            continue;
        }
        to.append(name.clone(), value.clone());
    }
    if keep_upgrade {
        to.insert(CONNECTION, HeaderValue::from_static("upgrade"));
    }
}

async fn answer_from_upstream(
    mut answer: Response<Incoming>,
    client_upgrade: Option<OnUpgrade>,
) -> Response<Body> {
    if answer.status() == StatusCode::SWITCHING_PROTOCOLS {
        return switch_protocols(&mut answer, client_upgrade);
    }
    let (parts, body) = answer.into_parts();
    let mut response = Response::new(Body::new(body));
    *response.status_mut() = parts.status;
    copy_response_headers(&parts.headers, response.headers_mut(), false);
    response
}

/// Answers `101` and relays the two upgraded connections to each other. An upstream that switches without the client
/// asking is refused, since nothing would be waiting for the socket.
fn switch_protocols(
    answer: &mut Response<Incoming>,
    client_upgrade: Option<OnUpgrade>,
) -> Response<Body> {
    let Some(client_upgrade) = client_upgrade else {
        return response::unavailable();
    };
    let upstream_upgrade = hyper::upgrade::on(&mut *answer);
    tokio::spawn(relay(client_upgrade, upstream_upgrade));
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    copy_response_headers(answer.headers(), response.headers_mut(), true);
    response
}

/// Copies bytes both ways until either side closes.
async fn relay(client: OnUpgrade, upstream: OnUpgrade) {
    let (Ok(client), Ok(upstream)) = (client.await, upstream.await) else {
        return;
    };
    let mut client = TokioIo::new(client);
    let mut upstream = TokioIo::new(upstream);
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}
