//! The MCP server of a job, run as `yukioshi-agentd job-tools`. It reads the agent's requests on
//! stdin, relays job tool calls to its job endpoint, and answers the handbook itself.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::client::{self, Client};
use crate::handbook_tool;
use crate::mcp::{self, Forward};
use crate::secret::Secret;
use crate::tools::definitions;

/// Most `job_wait` calls at once. Each one holds its own connection to the backend.
const MAX_WAITS: usize = 4;

struct Relay<S> {
    client: Mutex<Client<S>>,
    endpoint: PathBuf,
    waits: Semaphore,
    secret: Secret,
    live: bool,
}

/// The text of a job tool reply, or the backend's refusal.
fn text_of(reply: Value) -> Result<String, String> {
    reply
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "the backend sent no text".to_string())
}

#[async_trait]
impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Forward for Relay<S> {
    async fn call(&self, tool: &str, args: &Value) -> Result<String, String> {
        if tool == "handbook" {
            return handbook_tool::run(args);
        }
        if !self.live {
            return Err(
                "the job tools are not available for this job; only the handbook is".to_string()
            );
        }
        let params = json!({"secret": self.secret.as_str(), "tool": tool, "args": args});
        if tool == "job_wait" {
            // A wait can last minutes. It gets its own connection, so that the other calls of
            // this agent (job_list, job_stop, ...) are answered meanwhile.
            let _permit = self.waits.acquire().await.map_err(|error| error.to_string())?;
            let mut client = client::connect(&self.endpoint).await.map_err(|e| e.to_string())?;
            client.hello().await?;
            return text_of(client.call("jobtools.call", params).await?);
        }
        let reply = self.client.lock().await.call("jobtools.call", params).await?;
        text_of(reply)
    }
}

/// Runs the server on stdin and stdout until the agent closes them.
pub async fn run(endpoint: &Path, secret: Secret) -> std::io::Result<()> {
    let mut client = client::connect(endpoint).await?;
    client.hello().await.map_err(std::io::Error::other)?;
    let live = client
        .call("jobtools.check", json!({"secret": secret.as_str()}))
        .await
        .map(|reply| reply.get("live") == Some(&json!(true)))
        .unwrap_or(false);
    let relay = Relay {
        client: Mutex::new(client),
        endpoint: endpoint.to_path_buf(),
        waits: Semaphore::new(MAX_WAITS),
        secret,
        live,
    };
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    mcp::serve(stdin, tokio::io::stdout(), &relay, definitions(live)).await
}
