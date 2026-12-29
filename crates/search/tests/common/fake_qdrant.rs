//! A small Qdrant stand-in on 127.0.0.1: it answers the REST paths the store uses and keeps the points in memory.
//! It serves only the test that started it; the listening thread ends with the test process.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};

#[derive(Default)]
pub struct Collection {
    pub size: u64,
    pub points: Vec<Value>,
}

/// What the fake has seen: its collections and each request's method, path and api key.
#[derive(Default)]
pub struct State {
    pub collections: BTreeMap<String, Collection>,
    pub calls: Vec<(String, String, Option<String>)>,
}

pub struct FakeQdrant {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

impl FakeQdrant {
    pub fn start() -> Self {
        yukioshi_search::net::refuse_remote_hosts();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let address = listener.local_addr().expect("local address");
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream, &shared);
            }
        });
        Self { url: format!("http://{address}"), state }
    }
}

/// Reads one request, answers it and closes the connection.
fn serve(stream: TcpStream, state: &Arc<Mutex<State>>) {
    let Ok(read_half) = stream.try_clone() else { return };
    let mut reader = BufReader::new(read_half);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let (headers, body) = read_request(&mut reader);
    let api_key =
        headers.iter().find(|(name, _)| name == "api-key").map(|(_, value)| value.clone());
    let path = target.split('?').next().unwrap_or("").to_string();
    let parsed: Option<Value> =
        if body.is_empty() { None } else { serde_json::from_slice(&body).ok() };
    let (status, reply) = {
        let mut guard = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.calls.push((method.clone(), path.clone(), api_key));
        handle(&mut guard, &method, &path, parsed.as_ref())
    };
    let mut stream = stream;
    let text = reply.to_string();
    let head = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        text.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(text.as_bytes());
}

/// Reads the headers and the body (by Content-Length), with header names in lower case.
fn read_request(reader: &mut BufReader<TcpStream>) -> (Vec<(String, String)>, Vec<u8>) {
    let mut headers = Vec::new();
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            if name == "content-length" {
                length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    (headers, body)
}

fn handle(state: &mut State, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
    let Some(rest) = path.strip_prefix("/collections/") else {
        return (404, json!({ "status": "not found" }));
    };
    let (name, tail) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let name = name.to_string();
    if tail.is_empty() {
        return collection_route(state, &name, method, body);
    }
    if !state.collections.contains_key(&name) {
        return (404, json!({ "status": "not found" }));
    }
    points_route(state, &name, tail, method, body)
}

fn collection_route(
    state: &mut State,
    name: &str,
    method: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    match method {
        "GET" => match state.collections.get(name) {
            Some(collection) => (
                200,
                json!({ "result": { "config": { "params": { "vectors": { "size": collection.size } } } } }),
            ),
            None => (404, json!({ "status": "not found" })),
        },
        "PUT" => {
            let size =
                body.and_then(|b| b.pointer("/vectors/size")).and_then(Value::as_u64).unwrap_or(0);
            state.collections.insert(name.to_string(), Collection { size, points: Vec::new() });
            (200, json!({ "result": true }))
        }
        "DELETE" => {
            state.collections.remove(name);
            (200, json!({ "result": true }))
        }
        _ => (400, json!({ "status": "unsupported" })),
    }
}

fn points_route(
    state: &mut State,
    name: &str,
    tail: &str,
    method: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let Some(collection) = state.collections.get_mut(name) else {
        return (404, json!({ "status": "not found" }));
    };
    match (method, tail) {
        ("PUT", "/points") => {
            for point in
                body.and_then(|b| b.get("points")).and_then(Value::as_array).into_iter().flatten()
            {
                let id = point.get("id");
                collection.points.retain(|existing| existing.get("id") != id);
                collection.points.push(point.clone());
            }
            (200, json!({ "result": { "status": "completed" } }))
        }
        ("POST", "/points/delete") => {
            let path = body
                .and_then(|b| b.pointer("/filter/must/0/match/value"))
                .cloned()
                .unwrap_or(Value::Null);
            collection.points.retain(|point| point.pointer("/payload/path") != Some(&path));
            (200, json!({ "result": { "status": "completed" } }))
        }
        ("POST", "/points/scroll") => {
            (200, json!({ "result": { "points": collection.points, "next_page_offset": null } }))
        }
        ("POST", "/points/search") => {
            let hits = search_points(collection, body.unwrap_or(&Value::Null));
            (200, json!({ "result": hits }))
        }
        _ => (400, json!({ "status": "unsupported" })),
    }
}

/// Points that are not markers, scored by cosine similarity, above the threshold, best first, at most `limit`.
fn search_points(collection: &Collection, body: &Value) -> Vec<Value> {
    let query: Vec<f64> =
        body.get("vector").and_then(Value::as_array).map(|v| numbers(v)).unwrap_or_default();
    let threshold = body.get("score_threshold").and_then(Value::as_f64).unwrap_or(f64::MIN);
    let limit = body.get("limit").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut scored: Vec<(f64, Value)> = collection
        .points
        .iter()
        .filter(|point| point.pointer("/payload/marker") != Some(&Value::Bool(true)))
        .filter_map(|point| {
            let vector = numbers(point.get("vector").and_then(Value::as_array)?);
            let score = cosine(&vector, &query);
            (score >= threshold)
                .then(|| (score, json!({ "score": score, "payload": point.get("payload") })))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(limit).map(|(_, hit)| hit).collect()
}

fn numbers(values: &[Value]) -> Vec<f64> {
    values.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect()
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot: f64 = a.iter().enumerate().map(|(i, x)| x * b.get(i).copied().unwrap_or(0.0)).sum();
    let norm = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    dot / (norm(a) * norm(b))
}
