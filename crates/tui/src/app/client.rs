//! The HTTP side of the local service: plain HTTP/1.1 over a TCP connection, one
//! per request, and the event stream. The service listens on this computer only,
//! so there is no TLS.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{Value, json};
use thiserror::Error;

/// How long a request waits for the service before it is given up.
const TIMEOUT: Duration = Duration::from_secs(30);
/// The largest answer that is read.
const LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("the service address is not http://host:port: {0}")]
    Address(String),
    #[error("could not talk to the service: {0}")]
    Io(#[from] std::io::Error),
    #[error("the service answered {0}")]
    Status(u16),
    #[error("the service's answer could not be read: {0}")]
    Answer(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct Client {
    host: String,
    authorization: Option<String>,
}

impl Client {
    /// `url` is `http://host:port`; a password turns on basic authentication.
    pub fn new(url: &str, password: Option<&str>) -> Result<Self, ClientError> {
        let bad = || ClientError::Address(url.to_owned());
        let host = url.strip_prefix("http://").ok_or_else(bad)?.trim_end_matches('/');
        if host.is_empty() || host.contains(['/', '\r', '\n', ' ']) {
            return Err(bad());
        }
        let authorization =
            password.map(|password| format!("Basic {}", base64(&format!("yukioshi:{password}"))));
        Ok(Self { host: host.to_owned(), authorization })
    }

    /// The messages of a session, oldest first.
    pub fn messages(&self, session: &str) -> Result<Vec<Value>, ClientError> {
        let path = format!("/api/session/{session}/message?order=asc&limit=10000");
        let mut answer = self.request("GET", &path, None)?;
        match answer.get_mut("data").map(Value::take) {
            Some(Value::Array(messages)) => Ok(messages),
            _ => Ok(Vec::new()),
        }
    }

    /// The session's title, when it has one.
    pub fn title(&self, session: &str) -> Result<Option<String>, ClientError> {
        let answer = self.request("GET", &format!("/api/session/{session}"), None)?;
        Ok(answer["data"]["title"].as_str().map(str::to_owned))
    }

    /// The permission questions of a session that wait for an answer.
    pub fn permissions(&self, session: &str) -> Result<Vec<Value>, ClientError> {
        let path = format!("/api/session/{session}/permission");
        let mut answer = self.request("GET", &path, None)?;
        match answer.get_mut("data").map(Value::take) {
            Some(Value::Array(requests)) => Ok(requests),
            _ => Ok(Vec::new()),
        }
    }

    /// `decision` is `once`, `always` or `reject`.
    pub fn reply(&self, session: &str, request: &str, decision: &str) -> Result<(), ClientError> {
        // The id comes from the service and becomes part of a request line.
        if !request.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(ClientError::Address(request.to_owned()));
        }
        let path = format!("/api/session/{session}/permission/{request}/reply");
        self.request("POST", &path, Some(&json!({ "decision": decision })))?;
        Ok(())
    }

    pub fn prompt(&self, session: &str, text: &str, files: &[Value]) -> Result<(), ClientError> {
        let mut body = json!({ "text": text });
        if !files.is_empty() {
            body["files"] = Value::Array(files.to_vec());
        }
        self.request("POST", &format!("/api/session/{session}/prompt"), Some(&body))?;
        Ok(())
    }

    pub fn interrupt(&self, session: &str) -> Result<(), ClientError> {
        self.request("POST", &format!("/api/session/{session}/interrupt"), None)?;
        Ok(())
    }

    /// Reads the event stream and hands each event to `each`, until the stream
    /// ends or `each` returns `false`.
    pub fn events(&self, each: &mut dyn FnMut(Value) -> bool) -> Result<(), ClientError> {
        // Events may be far apart, so this connection never times out.
        let (mut reader, chunked) = self.open("GET", "/api/event", None, None)?;
        let mut pending = Vec::new();
        loop {
            let piece = if chunked { read_chunk(&mut reader)? } else { read_some(&mut reader)? };
            let Some(piece) = piece else { return Ok(()) };
            pending.extend_from_slice(&piece);
            while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                let data = line.strip_prefix(b"data:").map(<[u8]>::trim_ascii);
                if let Some(data) = data
                    && let Ok(event) = serde_json::from_slice(data)
                    && !each(event)
                {
                    return Ok(());
                }
            }
        }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ClientError> {
        let (mut reader, chunked) = self.open(method, path, body, Some(TIMEOUT))?;
        let mut answer = Vec::new();
        if chunked {
            while let Some(piece) = read_chunk(&mut reader)? {
                answer.extend_from_slice(&piece);
                if answer.len() as u64 > LIMIT {
                    break;
                }
            }
        } else {
            reader.take(LIMIT).read_to_end(&mut answer)?;
        }
        if answer.trim_ascii().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&answer)?)
    }

    /// Sends one request and reads up to the body. Returns the stream and
    /// whether the body comes in chunks.
    fn open(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Option<Duration>,
    ) -> Result<(BufReader<TcpStream>, bool), ClientError> {
        let address = self.host.to_socket_addrs()?.next();
        let address = address.ok_or_else(|| ClientError::Address(self.host.clone()))?;
        let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let body = body.map(Value::to_string).unwrap_or_default();
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\n", self.host);
        if let Some(authorization) = &self.authorization {
            head.push_str(&format!("Authorization: {authorization}\r\n"));
        }
        head.push_str("Connection: close\r\nContent-Type: application/json\r\n");
        head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.as_bytes())?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let status = line.split(' ').nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
        let mut chunked = false;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            let lower = line.to_ascii_lowercase();
            chunked |= lower.starts_with("transfer-encoding:") && lower.contains("chunked");
        }
        if !(200..300).contains(&status) {
            return Err(ClientError::Status(status));
        }
        Ok((reader, chunked))
    }
}

/// One chunk of a chunked body; `None` after the last one.
fn read_chunk(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<Vec<u8>>> {
    let mut size = String::new();
    if reader.read_line(&mut size)? == 0 {
        return Ok(None);
    }
    let size = size.trim().split(';').next().unwrap_or_default();
    let size = u64::from_str_radix(size, 16).unwrap_or(0);
    if size == 0 || size > LIMIT {
        return Ok(None);
    }
    let mut piece = Vec::new();
    reader.by_ref().take(size).read_to_end(&mut piece)?;
    reader.read_line(&mut String::new())?;
    Ok(Some(piece))
}

fn read_some(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<Vec<u8>>> {
    let piece = reader.fill_buf()?.to_vec();
    reader.consume(piece.len());
    Ok((!piece.is_empty()).then_some(piece))
}

fn base64(text: &str) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in text.as_bytes().chunks(3) {
        let mut word = [0_u8; 4];
        word[1..1 + group.len()].copy_from_slice(group);
        let bits = u32::from_be_bytes(word);
        for place in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * place) & 63) as usize];
            out.push(if place <= group.len() { char::from(digit) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn basic_authentication_is_encoded_as_base64() {
        assert_eq!(super::base64("yukioshi:secret"), "eXVraW9zaGk6c2VjcmV0");
        assert_eq!(super::base64("ab"), "YWI=");
    }
}
