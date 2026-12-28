//! One running `codex app-server`: writes requests, and matches the answers to them.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::AsyncWriteExt,
    sync::{mpsc, oneshot},
};
use yukioshi_agent_protocol::{AgentError, ChildControl};

/// Messages waiting to be written. Bounded: a server that stops reading makes calls wait here.
const OUTBOX_CAPACITY: usize = 256;

pub struct Conn {
    pub generation: u64,
    pub control: Arc<dyn ChildControl>,
    outbox: mpsc::Sender<String>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next_id: AtomicU64,
}

impl Conn {
    /// Takes the child's stdin. The writer task ends when the child stops reading.
    pub fn new(
        generation: u64,
        control: Arc<dyn ChildControl>,
        stdin: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
    ) -> Arc<Self> {
        let (outbox, lines) = mpsc::channel(OUTBOX_CAPACITY);
        tokio::spawn(write_lines(stdin, lines));
        Arc::new(Self {
            generation,
            control,
            outbox,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(0),
        })
    }

    /// Sends a request and waits for its answer. Returns the `result`, or an error for a JSON-RPC error.
    pub async fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, AgentError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, received) = oneshot::channel();
        lock(&self.pending).insert(id, answer);
        // The write waits for room in the outbox, so it is inside the limit as well.
        let waited = tokio::time::timeout(timeout, async {
            self.send(json!({"id": id, "method": method, "params": params})).await?;
            received
                .await
                .map_err(|_| AgentError::Exited(format!("codex app-server ended during {method}")))
        })
        .await;
        match waited {
            Ok(Ok(response)) => response_result(method, response),
            Ok(Err(error)) => {
                lock(&self.pending).remove(&id);
                Err(error)
            }
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(AgentError::Timeout(timeout))
            }
        }
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), AgentError> {
        self.send(json!({"method": method, "params": params})).await
    }

    /// Answers a request from the server. Never waits for the write, so it can be called from the reader.
    pub fn reply(self: &Arc<Self>, id: Value, result: Value) {
        let conn = self.clone();
        tokio::spawn(async move {
            let _ = conn.send(json!({"id": id, "result": result})).await;
        });
    }

    /// Answers a request from the server with an error, so that the server does not wait for it.
    pub fn reply_error(self: &Arc<Self>, id: Value, message: &str) {
        let conn = self.clone();
        let message = message.to_string();
        tokio::spawn(async move {
            let error = json!({"code": -32601, "message": message});
            let _ = conn.send(json!({"id": id, "error": error})).await;
        });
    }

    /// Passes an answer to the request that is waiting for it. Unknown ids are ignored.
    pub fn complete(&self, id: u64, response: Value) {
        if let Some(answer) = lock(&self.pending).remove(&id) {
            let _ = answer.send(response);
        }
    }

    /// Drops every waiting call, so that each one fails at once.
    pub fn fail_pending(&self) {
        lock(&self.pending).clear();
    }

    async fn send(&self, message: Value) -> Result<(), AgentError> {
        self.outbox
            .send(message.to_string())
            .await
            .map_err(|_| AgentError::Exited("codex app-server is not running".into()))
    }
}

fn response_result(method: &str, response: Value) -> Result<Value, AgentError> {
    if let Some(error) = response.get("error") {
        let message = error.get("message").and_then(Value::as_str).unwrap_or("no message");
        return Err(AgentError::Protocol(format!("{method} failed: {message}")));
    }
    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

async fn write_lines(
    mut stdin: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
    mut lines: mpsc::Receiver<String>,
) {
    while let Some(line) = lines.recv().await {
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        if stdin.write_all(&bytes).await.is_err() || stdin.flush().await.is_err() {
            return;
        }
    }
}

/// The state behind a mutex is never left half-changed by a panic, so a poisoned lock is still usable.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::{
        io,
        pin::Pin,
        task::{Context, Poll},
    };

    use async_trait::async_trait;
    use yukioshi_agent_protocol::ExitInfo;

    use super::*;

    /// A child that never reads its stdin, so the pipe to it stays full.
    struct StuckStdin;

    impl tokio::io::AsyncWrite for StuckStdin {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    struct NoChild;

    #[async_trait]
    impl ChildControl for NoChild {
        fn pid(&self) -> Option<u32> {
            None
        }

        fn stderr_tail(&self) -> String {
            String::new()
        }

        async fn wait(&self) -> ExitInfo {
            ExitInfo::default()
        }

        async fn stop(&self, _grace: Duration) -> ExitInfo {
            ExitInfo::default()
        }
    }

    #[tokio::test]
    async fn a_call_times_out_when_the_server_stops_reading_its_input() {
        let conn = Conn::new(1, Arc::new(NoChild), Box::new(StuckStdin));
        // The writer takes one line and then waits for the pipe; the outbox holds the rest.
        conn.notify("ping", json!({})).await.ok();
        tokio::task::yield_now().await;
        for _ in 0..OUTBOX_CAPACITY {
            conn.notify("ping", json!({})).await.ok();
        }
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            conn.call("ping", json!({}), Duration::from_millis(50)),
        )
        .await
        .expect("the call must not wait without a limit");
        assert!(matches!(result, Err(AgentError::Timeout(_))), "{result:?}");
    }
}
