//! Shared test helpers: a fake upstream on 127.0.0.1, a raw HTTP/1.1 client and a front started on a free port.
//! Raw requests let the tests send targets that normal clients refuse to send, such as `//host` and absolute-form.
#![allow(dead_code)]

use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use hyper::body::Incoming;
use hyper::header::{CONNECTION, CONTENT_TYPE, HeaderValue, LOCATION, UPGRADE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yukioshi_server::config::{Secret, ServerConfig, Upstream};
use yukioshi_server::sse::{ChannelBody, channel_body};
use yukioshi_server::{Running, start};

pub const PASSWORD: &str = "test-password-0001";

/// What the fake upstream saw and whether a client closed a stream it served.
#[derive(Default)]
pub struct Seen {
    pub requests: Mutex<Vec<String>>,
    pub sse_client_gone: AtomicBool,
}

pub struct FakeUpstream {
    pub port: u16,
    pub seen: Arc<Seen>,
    task: JoinHandle<()>,
}

impl FakeUpstream {
    pub fn upstream(&self) -> Upstream {
        Upstream::parse(&format!("http://127.0.0.1:{}", self.port)).expect("valid upstream address")
    }

    pub fn requests(&self) -> Vec<String> {
        self.seen.requests.lock().map(|items| items.clone()).unwrap_or_default()
    }
}

impl Drop for FakeUpstream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Starts the fake upstream on a free loopback port.
pub async fn fake_upstream() -> FakeUpstream {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("bind fake upstream");
    let port = listener.local_addr().expect("address").port();
    let seen = Arc::new(Seen::default());
    let shared = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let seen = shared.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request| {
                    let seen = seen.clone();
                    async move { Ok::<_, Infallible>(handle_upstream(request, seen).await) }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades()
                    .await;
            });
        }
    });
    FakeUpstream { port, seen, task }
}

/// The fake upstream's routes: echo, redirect, big stream, event stream, WebSocket echo and a pairing answer.
async fn handle_upstream(mut request: Request<Incoming>, seen: Arc<Seen>) -> Response<Body> {
    let path_and_query = request
        .uri()
        .path_and_query()
        .map_or_else(|| "/".to_owned(), |value| value.as_str().to_owned());
    let host = request
        .headers()
        .get(hyper::header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let headers: Vec<String> =
        request.headers().keys().map(|name| name.as_str().to_owned()).collect();
    let record =
        format!("{} {path_and_query} host={host} headers={}", request.method(), headers.join(","));
    if let Ok(mut requests) = seen.requests.lock() {
        requests.push(record.clone());
    }
    let route = request.uri().path().to_owned();
    match route.as_str() {
        "/redirect" => redirect(),
        "/big" => big_stream(),
        "/sse" => event_stream(seen),
        "/api/experimental/machine/link" | "/api/experimental/browser/tunnel" => {
            echo_upgrade(&mut request)
        }
        _ => text_response(&format!("upstream ok {path_and_query}\n")),
    }
}

fn text_response(text: &str) -> Response<Body> {
    let mut response = Response::new(Body::from(text.to_owned()));
    response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

fn redirect() -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    response.headers_mut().insert(LOCATION, HeaderValue::from_static("http://evil.example/"));
    response
}

/// Ten megabytes in one-megabyte chunks, so the proxy has to stream them.
fn big_stream() -> Response<Body> {
    let (sender, body) = channel_body();
    tokio::spawn(async move {
        let chunk = Bytes::from(vec![b'a'; 1024 * 1024]);
        for _ in 0..10 {
            if sender.send(chunk.clone()).await.is_err() {
                return;
            }
        }
    });
    Response::new(Body::new(body))
}

/// An event stream that sends one event and stays open until the client leaves.
fn event_stream(seen: Arc<Seen>) -> Response<Body> {
    let (sender, body): (mpsc::Sender<Bytes>, ChannelBody) = channel_body();
    tokio::spawn(async move {
        let _ = sender.send(Bytes::from_static(b"data: {\"type\":\"first\"}\n\n")).await;
        sender.closed().await;
        seen.sse_client_gone.store(true, Ordering::SeqCst);
    });
    let mut response = Response::new(Body::new(body));
    response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    response
}

/// Accepts the upgrade and echoes every byte back.
fn echo_upgrade(request: &mut Request<Incoming>) -> Response<Body> {
    let upgrade = hyper::upgrade::on(request);
    tokio::spawn(async move {
        let Ok(upgraded) = upgrade.await else { return };
        let (mut reader, mut writer) = tokio::io::split(TokioIo::new(upgraded));
        let _ = tokio::io::copy(&mut reader, &mut writer).await;
    });
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    response.headers_mut().insert(UPGRADE, HeaderValue::from_static("websocket"));
    response.headers_mut().insert(CONNECTION, HeaderValue::from_static("upgrade"));
    response
}

/// A free loopback port, found by binding and releasing it.
pub async fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("bind probe");
    listener.local_addr().expect("address").port()
}

/// The configuration the tests use: the test password, a free port and the given upstream.
pub async fn config_for(upstream: Upstream) -> ServerConfig {
    let mut config = ServerConfig::new(Secret::new(PASSWORD), upstream).expect("config");
    config.port = Some(free_port().await);
    config
}

/// Starts a front for the upstream with the test password.
pub async fn start_front(upstream: Upstream) -> Running {
    let config = config_for(upstream).await;
    start(config).await.expect("front starts")
}

pub fn basic(user: &str, password: &str) -> String {
    use base64::Engine;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
    )
}

pub fn good_basic() -> String {
    basic("yukioshi", PASSWORD)
}

/// A response read from the wire.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Sends raw bytes on a new connection and reads the whole answer. The request must ask for `Connection: close`.
pub async fn send_raw(port: u16, request: &str) -> Reply {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut data = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut data)).await;
    parse_reply(&data)
}

/// Parses an HTTP/1.1 answer, decoding a chunked body.
pub fn parse_reply(data: &[u8]) -> Reply {
    let split = find(data, b"\r\n\r\n").unwrap_or(data.len());
    let head = String::from_utf8_lossy(&data[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    let raw_body = data.get(split + 4..).unwrap_or(&[]);
    let chunked = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding") && value.contains("chunked")
    });
    let body = if chunked { dechunk(raw_body) } else { raw_body.to_vec() };
    Reply { status, headers, body }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn dechunk(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(line_end) = find(data, b"\r\n") {
        let size = usize::from_str_radix(String::from_utf8_lossy(&data[..line_end]).trim(), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = line_end + 2;
        let Some(chunk) = data.get(start..start + size) else { break };
        out.extend_from_slice(chunk);
        data = data.get(start + size + 2..).unwrap_or(&[]);
    }
    out
}

/// A plain `GET` with credentials and `Connection: close`.
pub fn get(path: &str, port: u16, extra: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {}\r\n{extra}Connection: close\r\n\r\n",
        good_basic()
    )
}

/// The address of the front as a socket address.
pub fn addr(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

pub async fn read_some(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> usize {
    let mut chunk = [0u8; 4096];
    match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await {
        Ok(Ok(count)) => {
            buffer.extend_from_slice(&chunk[..count]);
            count
        }
        _ => 0,
    }
}
