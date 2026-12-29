//! Tests the client against a small HTTP server written in this file. The server listens on
//! 127.0.0.1 and plays a script per test: headers, body pieces, pauses, and closes.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use yukioshi_ai::error::{AiError, ErrorKind};
use yukioshi_ai::event::{Event, FinishReason};
use yukioshi_ai::http::client::{Auth, Call, Client};
use yukioshi_ai::http::secret::Secret;
use yukioshi_ai::protocol::{Decoder, Protocol};
use yukioshi_ai::types::Request;

/// One step the test server takes after reading the request.
enum Piece {
    Write(Vec<u8>),
    Pause(Duration),
}

/// A protocol that reads `{"text": ...}` and `{"finish": true}` payloads.
struct Fake;

struct FakeDecoder;

impl Protocol for Fake {
    fn body(&self, _request: &Request) -> Result<Value, AiError> {
        Ok(json!({"stream": true}))
    }

    fn decoder(&self, _request: &Request) -> Box<dyn Decoder> {
        Box::new(FakeDecoder)
    }

    fn native_keys(&self) -> &'static [&'static str] {
        &[]
    }
}

static FAKE: Fake = Fake;

impl Decoder for FakeDecoder {
    fn push(&mut self, data: &str, out: &mut Vec<Event>) -> Result<(), AiError> {
        let value: Value = serde_json::from_str(data)
            .map_err(|error| AiError::invalid_output(format!("bad payload: {error}"), None))?;
        if let Some(text) = value.get("text").and_then(Value::as_str) {
            out.push(Event::TextDelta {
                id: "text".to_owned(),
                text: text.to_owned(),
                native: None,
            });
        }
        if value.get("finish").is_some() {
            out.push(Event::Finish {
                reason: FinishReason::Stop,
                detail: None,
                raw: None,
                usage: None,
                native: None,
            });
        }
        Ok(())
    }
}

fn sse_head() -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".to_vec()
}

fn text(data: &str) -> Piece {
    Piece::Write(format!("data: {data}\n\n").into_bytes())
}

/// Starts a server on 127.0.0.1 that answers one connection with `pieces`. The request it reads
/// (head and body) is sent on the returned channel.
async fn serve(pieces: Vec<Piece>) -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let (seen_tx, seen_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let request = read_request(&mut socket).await;
        let _ = seen_tx.send(request);
        for piece in pieces {
            match piece {
                Piece::Write(bytes) => {
                    if socket.write_all(&bytes).await.is_err() {
                        return;
                    }
                    let _ = socket.flush().await;
                }
                Piece::Pause(duration) => tokio::time::sleep(duration).await,
            }
        }
        let _ = socket.shutdown().await;
    });
    (format!("http://{address}/root/"), seen_rx)
}

/// Reads the request head and its declared body; returns them as text.
async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 1024];
    while let Ok(read @ 1..) = socket.read(&mut buffer).await {
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(end) = find(&bytes, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn request(base: &str, http: Value) -> Request {
    let value = json!({
        "model": {"id": "fake-model", "provider": "fake", "api": "fake", "protocol": "fake", "baseURL": base, "path": "/chat"},
        "messages": [],
        "http": http,
    });
    serde_json::from_value(value).expect("request")
}

struct Outcome {
    result: Result<(), AiError>,
    events: Vec<Event>,
}

async fn run(request: Request, auth: Auth) -> Outcome {
    let client = Client::new().expect("client");
    let (tx, mut rx) = mpsc::channel(64);
    let result = client
        .stream(Call { protocol: &FAKE, request, auth }, &tx, std::future::pending::<()>())
        .await;
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    Outcome { result, events }
}

fn key() -> Auth {
    Auth::bearer(Secret::new("sk-test-123"))
}

fn text_of(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            Event::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn error_of(outcome: Outcome) -> AiError {
    match outcome.result {
        Err(error) => error,
        Ok(()) => panic!("expected an error, got events {:?}", outcome.events),
    }
}

#[tokio::test]
async fn streams_events_and_sends_headers_query_and_body() {
    let (base, mut seen) = serve(vec![
        Piece::Write(sse_head()),
        text(r#"{"text":"Hello"}"#),
        text(r#"{"text":" world"}"#),
        text(r#"{"finish":true}"#),
    ])
    .await;
    let http = json!({
        "headers": {"x-extra": "yes", "authorization": "Bearer other"},
        "query": {"v": "2"},
        "body": {"extra": 7},
    });
    let outcome = run(request(&base, http), key()).await;
    assert!(outcome.result.is_ok(), "{:?}", outcome.result);
    assert_eq!(text_of(&outcome.events), "Hello world");
    assert!(matches!(outcome.events.last(), Some(Event::Finish { .. })));

    let sent = seen.recv().await.unwrap_or_default();
    let lower = sent.to_ascii_lowercase();
    assert!(sent.starts_with("POST /root/chat?v=2 HTTP/1.1"), "{sent}");
    assert!(lower.contains("authorization: bearer sk-test-123"), "{sent}");
    assert!(!lower.contains("bearer other"), "the credential must replace http.headers: {sent}");
    assert!(lower.contains("x-extra: yes"));
    assert!(lower.contains("content-type: application/json"));
    assert!(sent.contains(r#""extra":7"#) && sent.contains(r#""stream":true"#), "{sent}");
}

#[tokio::test]
async fn first_event_arrives_before_the_stream_ends() {
    let (base, _seen) = serve(vec![
        Piece::Write(sse_head()),
        text(r#"{"text":"early"}"#),
        Piece::Pause(Duration::from_millis(1500)),
        text(r#"{"finish":true}"#),
    ])
    .await;
    let client = Client::new().expect("client");
    let (tx, mut rx) = mpsc::channel(8);
    let call = Call { protocol: &FAKE, request: request(&base, json!({})), auth: key() };
    let started = Instant::now();
    let stream = tokio::spawn({
        let client = client.clone();
        async move { client.stream(call, &tx, std::future::pending::<()>()).await }
    });
    let first = rx.recv().await;
    let elapsed = started.elapsed();
    assert!(matches!(first, Some(Event::TextDelta { .. })), "{first:?}");
    assert!(elapsed < Duration::from_millis(1200), "first event took {elapsed:?}");
    let result = stream.await.unwrap_or(Err(AiError::new(ErrorKind::Cancelled, "join")));
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn error_status_is_classified_with_the_provider_message() {
    let body = r#"{"error":{"message":"Slow down"}}"#;
    let reply = format!(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After-Ms: 1500\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (base, _seen) = serve(vec![Piece::Write(reply.into_bytes())]).await;
    let error = error_of(run(request(&base, json!({})), key()).await);
    assert_eq!(error.kind, ErrorKind::RateLimit);
    assert_eq!(error.message, "Slow down");
    assert_eq!(error.retry_after_ms, Some(1500));
    assert!(yukioshi_ai::http::errors::is_retryable(&error));
}

#[tokio::test]
async fn a_stream_without_finish_is_incomplete() {
    let (base, _seen) = serve(vec![Piece::Write(sse_head()), text(r#"{"text":"partial"}"#)]).await;
    let outcome = run(request(&base, json!({})), key()).await;
    assert_eq!(text_of(&outcome.events), "partial");
    let error = error_of(outcome);
    assert_eq!(error.kind, ErrorKind::IncompleteStream);
    assert_eq!(error.message, "The provider response ended unexpectedly.");
}

#[tokio::test]
async fn events_after_the_finish_are_an_invalid_output() {
    let (base, _seen) = serve(vec![
        Piece::Write(sse_head()),
        text(r#"{"finish":true}"#),
        text(r#"{"text":"late"}"#),
    ])
    .await;
    let error = error_of(run(request(&base, json!({})), key()).await);
    assert_eq!(error.kind, ErrorKind::InvalidOutput);
    assert_eq!(error.message, "Provider emitted text-delta after the terminal event");
}

#[tokio::test]
async fn a_stalled_stream_times_out_with_the_chunk_message() {
    let (base, _seen) = serve(vec![
        Piece::Write(sse_head()),
        text(r#"{"text":"one"}"#),
        Piece::Pause(Duration::from_secs(10)),
    ])
    .await;
    let http = json!({"timeout": {"chunk": 200}});
    let error = error_of(run(request(&base, http), key()).await);
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert_eq!(
        error.message,
        "Provider stream stalled: no data for 200ms (raise the provider's chunkTimeout setting to wait longer)"
    );
}

#[tokio::test]
async fn no_response_headers_time_out() {
    let (base, _seen) = serve(vec![Piece::Pause(Duration::from_secs(10))]).await;
    let http = json!({"timeout": {"headers": 200}});
    let error = error_of(run(request(&base, http), key()).await);
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert_eq!(error.message, "Timed out waiting for response headers");
}

#[tokio::test]
async fn a_cancelled_call_stops_with_cancelled() {
    let (base, _seen) = serve(vec![Piece::Pause(Duration::from_secs(10))]).await;
    let client = Client::new().expect("client");
    let (tx, _rx) = mpsc::channel(8);
    let call = Call { protocol: &FAKE, request: request(&base, json!({})), auth: key() };
    let started = Instant::now();
    let result = client.stream(call, &tx, tokio::time::sleep(Duration::from_millis(150))).await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(result.err().map(|error| error.kind), Some(ErrorKind::Cancelled));
}

#[tokio::test]
async fn an_empty_key_fails_before_anything_is_sent() {
    let (base, mut seen) = serve(vec![Piece::Write(sse_head())]).await;
    let error = error_of(run(request(&base, json!({})), Auth::bearer(Secret::new(""))).await);
    assert_eq!(error.kind, ErrorKind::Authentication);
    assert_eq!(error.message, "Missing auth credential: apiKey");
    assert!(seen.try_recv().is_err(), "no request may be sent without a key");
}

#[tokio::test]
async fn a_model_without_base_url_is_an_invalid_request() {
    let value = json!({"model": {"id": "m", "provider": "p", "api": "a", "protocol": "fake"}, "messages": []});
    let request: Request = serde_json::from_value(value).expect("request");
    let error = error_of(run(request, key()).await);
    assert_eq!(error.kind, ErrorKind::InvalidRequest);
    assert!(error.message.ends_with("needs a baseURL"), "{}", error.message);
}

#[tokio::test]
async fn a_refused_connection_is_a_network_error_without_the_query() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let base = format!("http://{address}/");
    let http = json!({"query": {"api_key": "query-secret-123"}});
    let error = error_of(run(request(&base, http), key()).await);
    assert_eq!(error.kind, ErrorKind::Network);
    assert!(!error.message.contains("query-secret-123"), "{}", error.message);
}
