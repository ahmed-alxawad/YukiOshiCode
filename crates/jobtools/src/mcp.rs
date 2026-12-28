//! A minimal MCP server over stdio: JSON-RPC lines, the tools capability, and nothing else.
//! Written here instead of using an MCP crate, because the server needs only four methods and
//! a crate would bring a large async stack into the program.

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::wire::{self, Line};

use crate::tools::TOOL_NAMES;

const PROTOCOL: &str = "2025-06-18";
/// Longest request line accepted. A longer one is refused, not buffered.
pub const MAX_LINE: usize = wire::MAX_REQUEST;

/// Forwards one tool call to the backend, which owns the job tree.
#[async_trait::async_trait]
pub trait Forward: Send + Sync {
    async fn call(&self, tool: &str, args: &Value) -> Result<String, String>;
}

/// One request in flight: its reply comes back when the forwarded call ends.
type Pending<'a> = Pin<Box<dyn Future<Output = Value> + Send + 'a>>;

/// Serves requests until the input ends. Each line is one request or notification. A request
/// runs while the next lines are read, so a slow call (a `job_wait`) does not hold up the others.
/// Replies are written by this one loop, so two lines never interleave; they are matched to
/// their requests by id, as JSON-RPC allows them to come back in any order.
pub async fn serve<R, W, F>(
    input: R,
    mut output: W,
    forward: &F,
    tools: Value,
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin,
    F: Forward,
{
    // Reading runs on its own task, so no read is cancelled half way by the select below.
    let (lines_tx, mut lines) = mpsc::channel(1);
    let reader = tokio::spawn(read_lines(input, lines_tx));
    let result = answer(&mut lines, &mut output, forward, &tools).await;
    reader.abort();
    result
}

async fn read_lines<R: AsyncBufRead + Unpin>(
    mut input: R,
    lines: mpsc::Sender<std::io::Result<Line>>,
) {
    loop {
        let item = wire::read_bounded(&mut input, MAX_LINE).await;
        let last = !matches!(item, Ok(Line::Text(_) | Line::TooLong));
        if lines.send(item).await.is_err() || last {
            return;
        }
    }
}

async fn answer<W: AsyncWrite + Unpin, F: Forward>(
    lines: &mut mpsc::Receiver<std::io::Result<Line>>,
    output: &mut W,
    forward: &F,
    tools: &Value,
) -> std::io::Result<()> {
    let mut pending: Vec<Pending<'_>> = Vec::new();
    let mut open = true;
    loop {
        if !open && pending.is_empty() {
            return Ok(());
        }
        tokio::select! {
            item = lines.recv(), if open => match item {
                None | Some(Ok(Line::End)) => open = false,
                Some(Err(error)) => return Err(error),
                Some(Ok(Line::TooLong)) => {
                    write(output, &error(Value::Null, -32600, "request too long")).await?;
                }
                Some(Ok(Line::Text(text))) => match serde_json::from_str::<Value>(&text) {
                    Err(_) => write(output, &error(Value::Null, -32700, "not JSON")).await?,
                    Ok(request) => {
                        if let Some(id) = request.get("id").cloned() {
                            pending.push(Box::pin(async move {
                                handle(&request, id, forward, tools).await
                            }));
                        }
                    }
                },
            },
            reply = next_reply(&mut pending), if !pending.is_empty() => {
                write(output, &reply).await?;
            }
        }
    }
}

/// Resolves with the first pending reply that is ready, and takes it out of the list.
async fn next_reply(pending: &mut Vec<Pending<'_>>) -> Value {
    poll_fn(|cx| {
        for index in 0..pending.len() {
            if let Poll::Ready(reply) = pending[index].as_mut().poll(cx) {
                // The finished future is dropped with the list entry; its value is the reply.
                drop(pending.swap_remove(index));
                return Poll::Ready(reply);
            }
        }
        Poll::Pending
    })
    .await
}

async fn handle<F: Forward>(request: &Value, id: Value, forward: &F, tools: &Value) -> Value {
    match request.get("method").and_then(Value::as_str) {
        Some("initialize") => result(
            id,
            json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "yukioshi-jobs", "version": env!("CARGO_PKG_VERSION")},
            }),
        ),
        Some("ping") => result(id, json!({})),
        Some("tools/list") => result(id, json!({"tools": tools})),
        Some("tools/call") => call(request, id, forward).await,
        Some(other) => error(id, -32601, &format!("no method '{other}'")),
        None => error(id, -32600, "no method"),
    }
}

async fn call<F: Forward>(request: &Value, id: Value, forward: &F) -> Value {
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    if !TOOL_NAMES.contains(&name) {
        return error(
            id,
            -32602,
            &format!("no tool '{name}'; the job tools are {}", TOOL_NAMES.join(", ")),
        );
    }
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match forward.call(name, &args).await {
        Ok(text) => result(id, json!({"content": [{"type": "text", "text": text}]})),
        Err(text) => {
            result(id, json!({"content": [{"type": "text", "text": text}], "isError": true}))
        }
    }
}

async fn write<W: AsyncWrite + Unpin>(output: &mut W, message: &Value) -> std::io::Result<()> {
    let mut bytes = message.to_string().into_bytes();
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await
}

fn result(id: Value, value: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": value})
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}
