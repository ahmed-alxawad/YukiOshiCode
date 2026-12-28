//! The client side of the job endpoint: the MCP server of a job connects to the backend with it.
//! The wire is the transport's JSON-RPC, one object per line, and the first call is `hello`.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use self::unix as platform;
#[cfg(windows)]
use self::windows as platform;

use std::path::Path;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use yukioshi_agent_protocol::PROTOCOL_VERSION;

use crate::wire::{self, Line};

/// The longest reply the client accepts. The backend caps its own answers well below this.
const MAX_REPLY: usize = 1 << 20;

pub struct Client<S> {
    stream: BufReader<S>,
    next: u64,
}

/// Connects to the job endpoint at `path`.
pub async fn connect(path: &Path) -> std::io::Result<Client<platform::Stream>> {
    Ok(Client::new(platform::connect(path).await?))
}

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    pub fn new(stream: S) -> Self {
        Self { stream: BufReader::new(stream), next: 1 }
    }

    /// Says hello; the backend refuses a client with another protocol version.
    pub async fn hello(&mut self) -> Result<(), String> {
        self.call("hello", json!({"protocol_version": PROTOCOL_VERSION})).await.map(|_| ())
    }

    /// One call. The error text is the backend's message, which never holds a secret.
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut line = request.to_string();
        line.push('\n');
        self.stream
            .get_mut()
            .write_all(line.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        self.stream.get_mut().flush().await.map_err(|error| error.to_string())?;
        loop {
            let reply = self.read_reply().await?;
            if reply.get("id") != Some(&json!(id)) {
                continue;
            }
            if let Some(error) = reply.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the backend refused the call");
                return Err(message.to_string());
            }
            return Ok(reply.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn read_reply(&mut self) -> Result<Value, String> {
        match wire::read_bounded(&mut self.stream, MAX_REPLY).await {
            Ok(Line::Text(text)) => serde_json::from_str(&text)
                .map_err(|_| "the backend sent a reply that is not JSON".to_string()),
            Ok(Line::TooLong) => Err("the backend sent a reply that is too long".to_string()),
            Ok(Line::End) => Err("the backend closed the connection".to_string()),
            Err(error) => Err(error.to_string()),
        }
    }
}
