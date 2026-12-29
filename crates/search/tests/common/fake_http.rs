//! A local HTTP server for the embedding tests: it answers every request with one status and body, and keeps
//! what it was sent. It serves only the test that started it; the thread ends with the test process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;

/// One request as the server received it. Header names are in lower case.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
}

/// Answers one request with a status and a JSON text.
pub type Responder = Arc<dyn Fn(&Recorded) -> (u16, String) + Send + Sync>;

pub struct FakeHttp {
    pub url: String,
    pub seen: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeHttp {
    /// Starts a server that answers every request with `status` and `body`.
    pub fn start(status: u16, body: &str) -> Self {
        let body = body.to_string();
        Self::start_with(Arc::new(move |_| (status, body.clone())))
    }

    /// Starts a server whose answer depends on the request.
    pub fn start_with(responder: Responder) -> Self {
        // Every client a test builds may reach only the loopback address.
        yukioshi_search::net::refuse_remote_hosts();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let address = listener.local_addr().expect("local address");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&seen);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &responder, &shared);
            }
        });
        Self { url: format!("http://{address}"), seen }
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}

fn answer(mut stream: TcpStream, responder: &Responder, seen: &Arc<Mutex<Vec<Recorded>>>) {
    let Ok(read_half) = stream.try_clone() else { return };
    let mut reader = BufReader::new(read_half);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let (headers, raw) = read_headers_and_body(&mut reader);
    let parsed = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let recorded = Recorded { method, target, headers, body: parsed };
    let (status, body) = responder(&recorded);
    seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(recorded);
    let head = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn read_headers_and_body(reader: &mut BufReader<TcpStream>) -> (Vec<(String, String)>, Vec<u8>) {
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
