//! End to end: each provider sends a recorded TypeScript request to a tiny server on 127.0.0.1 that
//! answers with the recorded stream of one cassette. Checks the request target, the headers, the body
//! and the events the client hands back. No test contacts a real provider.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use yukioshi_ai::http::client::{Call, Client};
use yukioshi_ai::providers::anthropic;
use yukioshi_ai::providers::google;
use yukioshi_ai::providers::openai::{self, OpenAiSettings};
use yukioshi_ai::providers::openai_compatible;
use yukioshi_ai::providers::route::Provider;
use yukioshi_ai::providers::settings::{Definition, HostedSettings, Settings};
use yukioshi_ai::stream::partial_input;
use yukioshi_ai::types::Request;
use yukioshi_ai::{Event, protocols};

const CALLS: &str = include_str!("golden/calls.json");
const KEY: &str = "sk-made-up-e2e";
const EVENT_BUFFER: usize = 4096;

/// What the local server received.
struct Seen {
    target: String,
    headers: BTreeMap<String, String>,
    body: Value,
}

/// Which provider a case builds.
#[derive(Clone, Copy)]
enum Kind {
    Anthropic,
    OpenAi,
    Compatible,
    Google,
}

/// One recorded call to replay against a provider.
struct Case {
    cassette: &'static str,
    kind: Kind,
    /// The request target the provider must be called with, under the `/v1` base.
    target: &'static str,
    /// The credential header and the value it must carry.
    auth: (&'static str, &'static str),
}

/// The settings of one case. A compatible host is named as the recording named it, since its
/// provider options are keyed by that name.
fn provider(kind: Kind, base_url: &str, host: &str) -> Result<Provider, String> {
    let mut object =
        json!({ "apiKey": KEY, "baseURL": base_url }).as_object().cloned().unwrap_or_default();
    if matches!(kind, Kind::Compatible) {
        object.insert("provider".to_owned(), Value::String(host.to_owned()));
    }
    let fail = |error: yukioshi_ai::AiError| error.to_string();
    Ok(match kind {
        Kind::Anthropic => anthropic::anthropic(Settings::from_object(&object).map_err(fail)?),
        Kind::OpenAi => openai::openai(OpenAiSettings::from_object(&object).map_err(fail)?),
        Kind::Compatible => openai_compatible::openai_compatible(
            HostedSettings::from_object(&object).map_err(fail)?,
        ),
        Kind::Google => google::google(Settings::from_object(&object).map_err(fail)?),
    })
}

fn recording(cassette: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/ai/test/fixtures/recordings")
        .join(cassette);
    let text = std::fs::read_to_string(path).expect("cassette is readable");
    serde_json::from_str(&text).expect("cassette is JSON")
}

fn call(cassette: &str) -> Value {
    let calls: Vec<Value> = serde_json::from_str(CALLS).expect("calls.json loads");
    calls
        .into_iter()
        .find(|call| call["cassette"] == cassette)
        .unwrap_or_else(|| panic!("no recorded call for {cassette}"))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Reads one request: its head as text and its body, by Content-Length.
async fn read_request(socket: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(end) = find(&buffer, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                })
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let start = end + 4;
            while buffer.len() < start + length {
                let read = socket.read(&mut chunk).await.map_err(|e| e.to_string())?;
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            let stop = (start + length).min(buffer.len());
            return Ok((head, buffer[start..stop].to_vec()));
        }
        let read = socket.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("connection closed before the request head ended".to_owned());
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn parse_head(head: &str) -> (String, BTreeMap<String, String>) {
    let mut lines = head.lines();
    let target =
        lines.next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    (target, headers)
}

/// Answers one request with the recorded stream and reports what it received.
async fn serve(listener: TcpListener, reply: String) -> Result<Seen, String> {
    let (mut socket, _) = listener.accept().await.map_err(|e| e.to_string())?;
    let (head, body) = read_request(&mut socket).await?;
    let (target, headers) = parse_head(&head);
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
        reply.len()
    );
    socket.write_all(response.as_bytes()).await.map_err(|e| e.to_string())?;
    socket.shutdown().await.map_err(|e| e.to_string())?;
    let body = serde_json::from_slice(&body).map_err(|e| format!("body is not JSON: {e}"))?;
    Ok(Seen { target, headers, body })
}

/// Events in the shape the TypeScript recording holds them: a tool input carries its parsed partial input.
fn as_recorded(events: Vec<Event>) -> Vec<Value> {
    let mut raw: BTreeMap<String, String> = BTreeMap::new();
    events
        .into_iter()
        .map(|event| {
            let parsed = match &event {
                Event::ToolInputDelta { id, text, .. } => {
                    let collected = raw.entry(id.clone()).or_default();
                    collected.push_str(text);
                    Some(partial_input(collected))
                }
                _ => None,
            };
            let mut value = serde_json::to_value(event).unwrap_or(Value::Null);
            if let Some(parsed) = parsed {
                value["input"] = parsed;
            }
            value
        })
        .collect()
}

/// The first top-level field where the recorded and the sent body differ, shortened for the report.
fn body_difference(recorded: &Value, sent: &Value) -> String {
    let short =
        |value: Option<&Value>| value.map(|v| v.to_string().chars().take(160).collect::<String>());
    match (recorded.as_object(), sent.as_object()) {
        (Some(a), Some(b)) => a
            .keys()
            .chain(b.keys())
            .find(|key| a.get(*key) != b.get(*key))
            .map(|key| {
                format!("{key}: recorded {:?}, sent {:?}", short(a.get(key)), short(b.get(key)))
            })
            .unwrap_or_else(|| "no top-level field differs".to_owned()),
        _ => "the body is not an object".to_owned(),
    }
}

fn check_seen(seen: &Seen, case: &Case, request_body: &Value) -> Result<(), String> {
    let expected_target = format!("/v1{}", case.target);
    if seen.target != expected_target {
        return Err(format!("target {} differs from {expected_target}", seen.target));
    }
    if seen.headers.get("content-type").map(String::as_str) != Some("application/json") {
        return Err("content-type is not application/json".to_owned());
    }
    let (name, value) = case.auth;
    if seen.headers.get(name).map(String::as_str) != Some(value) {
        return Err(format!("{name} header is not the configured credential"));
    }
    if &seen.body != request_body {
        return Err(format!(
            "request body differs from the recorded body: {}",
            body_difference(request_body, &seen.body)
        ));
    }
    Ok(())
}

async fn replay(case: &Case) -> Result<(), String> {
    let recorded = call(case.cassette);
    let interaction = recording(case.cassette)["interactions"]
        [recorded["index"].as_u64().unwrap_or(0) as usize]
        .clone();
    let reply = interaction["response"]["body"].as_str().unwrap_or_default().to_owned();
    let expected_body: Value =
        serde_json::from_str(interaction["request"]["body"].as_str().unwrap_or("null"))
            .map_err(|e| format!("recorded body: {e}"))?;

    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let server = tokio::spawn(serve(listener, reply));

    let model = &recorded["request"]["model"];
    let provider = provider(
        case.kind,
        &format!("http://127.0.0.1:{port}/v1"),
        model["provider"].as_str().unwrap_or_default(),
    )?;
    // The recording's own facts about the model: the API it used and its compatibility and capabilities.
    let definition = Definition {
        api: model["api"].as_str().map(str::to_owned),
        capabilities: model.get("capabilities").cloned(),
        compatibility: model.get("compatibility").cloned(),
        limits: model.get("limits").cloned(),
    };
    let route = provider
        .model_as(model["id"].as_str().unwrap_or_default(), &definition)
        .map_err(|e| e.to_string())?;
    let mut request_json = recorded["request"].clone();
    request_json["model"] = route.json().clone();
    let request: Request =
        serde_json::from_value(request_json).map_err(|e| format!("request: {e}"))?;
    let protocol = protocols::for_id(&route.model().map_err(|e| e.to_string())?.protocol)
        .ok_or("the model names no known protocol")?;
    let auth = route.auth(&|_: &str| Option::<String>::None).map_err(|e| e.to_string())?;

    let (sender, mut receiver) = mpsc::channel(EVENT_BUFFER);
    let client = Client::new().map_err(|e| e.to_string())?;
    let streamed = client
        .stream(Call { protocol, request, auth }, &sender, std::future::pending::<()>())
        .await;
    drop(sender);
    if let Err(error) = streamed {
        server.abort();
        return Err(format!("stream: {error}"));
    }
    let seen = server.await.map_err(|e| e.to_string())??;

    let mut events = Vec::new();
    while let Some(event) = receiver.recv().await {
        events.push(event);
    }
    check_seen(&seen, case, &expected_body)?;
    let expected_events = recorded["events"].as_array().cloned().unwrap_or_default();
    let actual = as_recorded(events);
    if actual != expected_events {
        return Err(format!(
            "events differ: {} sent, {} recorded",
            actual.len(),
            expected_events.len()
        ));
    }
    Ok(())
}

#[tokio::test]
async fn anthropic_messages_streams_the_recorded_answer() {
    let case = Case {
        cassette: "pdf/anthropic-user-input.json",
        kind: Kind::Anthropic,
        target: "/messages",
        auth: ("x-api-key", KEY),
    };
    replay(&case).await.expect("anthropic replays the recorded stream");
}

#[tokio::test]
async fn openai_responses_streams_the_recorded_answer() {
    let case = Case {
        cassette: "pdf/openai-user-input.json",
        kind: Kind::OpenAi,
        target: "/responses",
        auth: ("authorization", "Bearer sk-made-up-e2e"),
    };
    replay(&case).await.expect("openai responses replays the recorded stream");
}

#[tokio::test]
async fn openai_compatible_chat_streams_the_recorded_answer() {
    let case = Case {
        cassette: "deepinfra-chat/deepinfra-llama-3-3-70b-text.json",
        kind: Kind::Compatible,
        target: "/chat/completions",
        auth: ("authorization", "Bearer sk-made-up-e2e"),
    };
    replay(&case).await.expect("openai-compatible chat replays the recorded stream");
}

#[tokio::test]
async fn google_generate_content_streams_the_recorded_answer() {
    let case = Case {
        cassette: "pdf/gemini-user-input.json",
        kind: Kind::Google,
        target: "/models/gemini-3.5-flash:streamGenerateContent?alt=sse",
        auth: ("x-goog-api-key", KEY),
    };
    replay(&case).await.expect("google replays the recorded stream");
}

#[tokio::test]
async fn open_responses_streams_the_recorded_answer() {
    let case = Case {
        cassette: "digitalocean-responses/calls-a-freeform-text-tool.json",
        kind: Kind::Compatible,
        target: "/responses",
        auth: ("authorization", "Bearer sk-made-up-e2e"),
    };
    replay(&case).await.expect("open-responses replays the recorded stream");
}
