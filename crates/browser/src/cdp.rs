//! Chrome DevTools Protocol over a pipe. Each message is one JSON object, and a NUL byte ends it.
//! A request has a number, and its answer repeats that number. An event has no number and may name
//! the session it belongs to. The launcher hands in the two ends of the pipe; this module reads and
//! writes them and nothing else.

use std::{collections::HashMap, sync::Arc, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{Mutex, broadcast, oneshot},
    task::JoinHandle,
};

/// The time limit of one request. A slower answer is abandoned, and the caller decides what happens next.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest message accepted. A full-page screenshot in base64 can be large; a message beyond this
/// means the browser is broken, so it is refused instead of buffered.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// Events a slow subscriber may fall behind by before it is told how many it missed.
const EVENT_BUFFER: usize = 256;
const NUL: u8 = 0;

#[derive(Debug, thiserror::Error)]
pub enum CdpError {
    #[error("the browser did not answer {method} within {limit:?}")]
    Timeout { method: String, limit: Duration },
    #[error("the browser refused {method} ({code}): {message}")]
    Refused { method: String, code: i64, message: String },
    #[error("the browser connection closed: {0}")]
    Closed(String),
    #[error("the browser missed {0} events because the subscriber was too slow")]
    EventsMissed(u64),
    #[error("a browser message is larger than {MAX_MESSAGE} bytes")]
    MessageTooLarge,
    #[error("the browser pipe failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("a request could not be encoded: {0}")]
    Encode(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct CdpEvent {
    pub session_id: Option<String>,
    pub method: String,
    pub params: Value,
}

pub struct Events {
    receiver: broadcast::Receiver<CdpEvent>,
}

impl Events {
    /// Events from a channel that a test sends into, for the modules that handle events.
    #[cfg(test)]
    pub(crate) fn from_receiver(receiver: broadcast::Receiver<CdpEvent>) -> Self {
        Self { receiver }
    }

    /// The next event. An error for missed events does not end the stream: the next call continues.
    pub async fn next(&mut self) -> Result<CdpEvent, CdpError> {
        match self.receiver.recv().await {
            Ok(event) => Ok(event),
            Err(broadcast::error::RecvError::Lagged(missed)) => Err(CdpError::EventsMissed(missed)),
            Err(broadcast::error::RecvError::Closed) => {
                Err(CdpError::Closed("no more events will come".to_string()))
            }
        }
    }
}

pub struct Client {
    shared: Arc<Shared>,
    writer: Mutex<Box<dyn AsyncWrite + Send + Unpin>>,
    limit: Duration,
    reader_task: JoinHandle<()>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    last_id: u64,
    pending: HashMap<u64, Pending>,
    events: Option<broadcast::Sender<CdpEvent>>,
    closed: Option<String>,
}

struct Pending {
    method: String,
    reply: oneshot::Sender<Result<Value, CdpError>>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<u64>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
    result: Option<Value>,
    error: Option<RawError>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
}

#[derive(Deserialize)]
struct RawError {
    code: i64,
    message: String,
}

impl Client {
    /// Reads answers and events from `reader` and writes requests to `writer`, on a task of its own.
    /// Dropping the client stops that task.
    pub fn new<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        Self::with_limit(reader, writer, REQUEST_TIMEOUT)
    }

    fn with_limit<R, W>(reader: R, writer: W, limit: Duration) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let shared = Arc::new(Shared {
            state: Mutex::new(State { events: Some(events), ..State::default() }),
        });
        let reader_task = tokio::spawn(read_loop(BufReader::new(reader), Arc::clone(&shared)));
        Self { shared, writer: Mutex::new(Box::new(writer)), limit, reader_task }
    }

    /// Sends a request to the browser itself.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.request(None, method, params).await
    }

    /// Sends a request to one session of the browser, such as one tab.
    pub async fn call_in(
        &self,
        session_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.request(Some(session_id), method, params).await
    }

    /// Attaches to a target and returns the session that controls it.
    pub async fn attach(&self, target_id: &str) -> Result<String, CdpError> {
        let answer = self
            .call("Target.attachToTarget", json!({ "targetId": target_id, "flatten": true }))
            .await?;
        answer["sessionId"].as_str().map(str::to_string).ok_or_else(|| {
            CdpError::Closed(
                "the browser answered Target.attachToTarget without a session".to_string(),
            )
        })
    }

    /// Starts receiving events. Only events that arrive after this call are seen.
    pub async fn subscribe(&self) -> Result<Events, CdpError> {
        let state = self.shared.state.lock().await;
        match (&state.events, &state.closed) {
            (Some(events), _) => Ok(Events { receiver: events.subscribe() }),
            (None, Some(reason)) => Err(CdpError::Closed(reason.clone())),
            (None, None) => Err(CdpError::Closed("the browser connection is not open".to_string())),
        }
    }

    async fn request(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        let (id, answer) = self.register(method).await?;
        let frame = request_frame(id, session_id, method, params)?;
        if let Err(err) = self.write(&frame).await {
            self.forget(id).await;
            return Err(err);
        }
        match tokio::time::timeout(self.limit, answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CdpError::Closed("the browser connection closed".to_string())),
            Err(_) => {
                self.forget(id).await;
                Err(CdpError::Timeout { method: method.to_string(), limit: self.limit })
            }
        }
    }

    async fn register(
        &self,
        method: &str,
    ) -> Result<(u64, oneshot::Receiver<Result<Value, CdpError>>), CdpError> {
        let mut state = self.shared.state.lock().await;
        if let Some(reason) = &state.closed {
            return Err(CdpError::Closed(reason.clone()));
        }
        state.last_id += 1;
        let id = state.last_id;
        let (reply, answer) = oneshot::channel();
        state.pending.insert(id, Pending { method: method.to_string(), reply });
        Ok((id, answer))
    }

    async fn forget(&self, id: u64) {
        self.shared.state.lock().await.pending.remove(&id);
    }

    async fn write(&self, frame: &[u8]) -> Result<(), CdpError> {
        let mut writer = self.writer.lock().await;
        writer.write_all(frame).await?;
        writer.flush().await?;
        Ok(())
    }
}

fn request_frame(
    id: u64,
    session_id: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Vec<u8>, CdpError> {
    let mut message = json!({ "id": id, "method": method, "params": params });
    if let Some(session_id) = session_id {
        message["sessionId"] = json!(session_id);
    }
    let mut frame = serde_json::to_vec(&message)?;
    frame.push(NUL);
    Ok(frame)
}

async fn read_loop<R: AsyncRead + Unpin>(mut reader: BufReader<R>, shared: Arc<Shared>) {
    let reason = loop {
        match read_frame(&mut reader, MAX_MESSAGE).await {
            Ok(Some(frame)) => {
                if let Err(reason) = dispatch(&shared, &frame).await {
                    break reason;
                }
            }
            Ok(None) => break "the browser closed the pipe".to_string(),
            Err(err) => break err.to_string(),
        }
    };
    close(&shared, reason).await;
}

/// Reads one NUL-terminated message. `Ok(None)` means the pipe ended between messages.
async fn read_frame<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> Result<Option<Vec<u8>>, CdpError> {
    let mut frame = Vec::new();
    loop {
        let (take, done) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                if frame.is_empty() {
                    return Ok(None);
                }
                return Err(CdpError::Closed(
                    "the pipe ended in the middle of a message".to_string(),
                ));
            }
            match available.iter().position(|&byte| byte == NUL) {
                Some(end) => {
                    frame.extend_from_slice(&available[..end]);
                    (end + 1, true)
                }
                None => {
                    frame.extend_from_slice(available);
                    (available.len(), false)
                }
            }
        };
        reader.consume(take);
        if frame.len() > max {
            return Err(CdpError::MessageTooLarge);
        }
        if done {
            return Ok(Some(frame));
        }
    }
}

/// Routes one message to the caller that waits for it, or to the event subscribers. An error here
/// ends the connection: a message that cannot be read leaves no way to know what came next.
async fn dispatch(shared: &Shared, frame: &[u8]) -> Result<(), String> {
    let message: Message = serde_json::from_slice(frame)
        .map_err(|err| format!("the browser sent a message that could not be read: {err}"))?;
    match (message.id, message.method) {
        (Some(id), _) => answer(shared, id, message.result, message.error).await,
        (None, Some(method)) => {
            publish(
                shared,
                CdpEvent { session_id: message.session_id, method, params: message.params },
            )
            .await
        }
        (None, None) => {}
    }
    Ok(())
}

async fn answer(shared: &Shared, id: u64, result: Option<Value>, error: Option<RawError>) {
    let Some(pending) = shared.state.lock().await.pending.remove(&id) else {
        // The caller gave up after its time limit, so nobody waits for this answer.
        return;
    };
    let outcome = match error {
        Some(error) => Err(CdpError::Refused {
            method: pending.method,
            code: error.code,
            message: error.message,
        }),
        None => Ok(result.unwrap_or(Value::Null)),
    };
    // The caller may have stopped waiting in the meantime; then nobody needs the answer.
    let _ = pending.reply.send(outcome);
}

async fn publish(shared: &Shared, event: CdpEvent) {
    if let Some(events) = &shared.state.lock().await.events {
        // Without subscribers the send fails, which is fine: nobody asked for events.
        let _ = events.send(event);
    }
}

/// Ends the connection: later calls fail with `reason`, waiting calls get it, and subscribers see the end.
async fn close(shared: &Shared, reason: String) {
    let mut state = shared.state.lock().await;
    state.events = None;
    for (_, pending) in state.pending.drain() {
        let _ = pending.reply.send(Err(CdpError::Closed(reason.clone())));
    }
    state.closed = Some(reason);
}

/// A browser on the other end of a pipe, for tests of the modules that send requests.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use tokio::io::{DuplexStream, duplex};

    /// The browser's side of the pipe: it reads the client's requests and writes its answers.
    pub(crate) struct FakeBrowser {
        requests: BufReader<DuplexStream>,
        pub(crate) answers: DuplexStream,
    }

    impl FakeBrowser {
        pub(crate) async fn next_request(&mut self) -> Value {
            let frame = read_frame(&mut self.requests, MAX_MESSAGE)
                .await
                .expect("the request is readable")
                .expect("a request arrives");
            serde_json::from_slice(&frame).expect("the request is JSON")
        }

        pub(crate) async fn send(&mut self, message: Value) {
            let mut frame = serde_json::to_vec(&message).expect("the message encodes");
            frame.push(NUL);
            self.answers.write_all(&frame).await.expect("the answer is written");
        }
    }

    pub(crate) fn fake_browser(limit: Duration) -> (Client, FakeBrowser) {
        let (to_browser, from_client) = duplex(64 * 1024);
        let (to_client, from_browser) = duplex(64 * 1024);
        let client = Client::with_limit(from_browser, to_browser, limit);
        let browser = FakeBrowser { requests: BufReader::new(from_client), answers: to_client };
        (client, browser)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::fake_browser;
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn answer_returns_to_the_request_with_its_number() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (answer, ()) = tokio::join!(client.call("Browser.getVersion", json!({})), async {
            let request = browser.next_request().await;
            assert_eq!(request["method"], "Browser.getVersion");
            browser.send(json!({ "id": request["id"], "result": { "product": "Brave" } })).await;
        });
        assert_eq!(answer.expect("the call succeeds")["product"], "Brave");
    }

    #[tokio::test]
    async fn answers_match_their_requests_when_they_come_out_of_order() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (first, second, ()) = tokio::join!(
            client.call("Page.navigate", json!({})),
            client.call("Page.reload", json!({})),
            async {
                let one = browser.next_request().await;
                let two = browser.next_request().await;
                browser.send(json!({ "id": two["id"], "result": { "which": "second" } })).await;
                browser.send(json!({ "id": one["id"], "result": { "which": "first" } })).await;
            }
        );
        assert_eq!(first.expect("the first call succeeds")["which"], "first");
        assert_eq!(second.expect("the second call succeeds")["which"], "second");
    }

    #[tokio::test]
    async fn refusal_keeps_the_code_and_the_message() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (answer, ()) = tokio::join!(client.call("DOM.resolveNode", json!({})), async {
            let request = browser.next_request().await;
            browser
                .send(json!({ "id": request["id"], "error": { "code": -32000, "message": "No node" } }))
                .await;
        });
        match answer {
            Err(CdpError::Refused { method, code, message }) => {
                assert_eq!(method, "DOM.resolveNode");
                assert_eq!(code, -32000);
                assert_eq!(message, "No node");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn session_requests_and_events_name_their_session() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let mut events = client.subscribe().await.expect("the connection is open");
        let (answer, ()) = tokio::join!(client.call_in("S1", "Page.enable", json!({})), async {
            let request = browser.next_request().await;
            assert_eq!(request["sessionId"], "S1");
            browser
                .send(json!({ "method": "Page.loadEventFired", "sessionId": "S1", "params": { "timestamp": 1 } }))
                .await;
            browser.send(json!({ "id": request["id"], "result": {} })).await;
        });
        answer.expect("the session call succeeds");
        let event = events.next().await.expect("the event arrives");
        assert_eq!(event.method, "Page.loadEventFired");
        assert_eq!(event.session_id.as_deref(), Some("S1"));
    }

    #[tokio::test]
    async fn attach_returns_the_session_of_the_target() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (session, ()) = tokio::join!(client.attach("T1"), async {
            let request = browser.next_request().await;
            assert_eq!(request["method"], "Target.attachToTarget");
            assert_eq!(request["params"]["targetId"], "T1");
            assert_eq!(request["params"]["flatten"], true);
            browser.send(json!({ "id": request["id"], "result": { "sessionId": "S9" } })).await;
        });
        assert_eq!(session.expect("the attach succeeds"), "S9");
    }

    #[tokio::test]
    async fn a_late_answer_after_the_time_limit_is_dropped() {
        let (client, mut browser) = fake_browser(Duration::from_millis(50));
        let (timed_out, ()) = tokio::join!(client.call("Page.navigate", json!({})), async {
            browser.next_request().await;
        });
        assert!(matches!(timed_out, Err(CdpError::Timeout { .. })), "got {timed_out:?}");

        let (answer, ()) = tokio::join!(client.call("Page.reload", json!({})), async {
            let late = browser.next_request().await;
            let old_id = late["id"].as_u64().expect("the id is a number");
            browser.send(json!({ "id": old_id - 1, "result": { "late": true } })).await;
            browser.send(json!({ "id": old_id, "result": { "fresh": true } })).await;
        });
        assert_eq!(answer.expect("the next call succeeds")["fresh"], true);
    }

    #[tokio::test]
    async fn a_closed_pipe_fails_the_waiting_calls() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (answer, ()) = tokio::join!(client.call("Page.navigate", json!({})), async {
            browser.next_request().await;
            drop(browser);
        });
        assert!(matches!(answer, Err(CdpError::Closed(_))), "got {answer:?}");
        assert!(matches!(client.subscribe().await, Err(CdpError::Closed(_))));
    }

    #[tokio::test]
    async fn an_unreadable_message_closes_the_connection() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (answer, ()) = tokio::join!(client.call("Page.navigate", json!({})), async {
            browser.next_request().await;
            browser.answers.write_all(b"not json\0").await.expect("written");
        });
        match answer {
            Err(CdpError::Closed(reason)) => {
                assert!(reason.contains("could not be read"), "got {reason}")
            }
            other => panic!("expected the connection to close, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_slow_subscriber_is_told_what_it_missed() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let mut events = client.subscribe().await.expect("the connection is open");
        let overflow = EVENT_BUFFER + 10;
        // The answer comes after the events, so once the call returns every event has been published.
        let (answer, ()) = tokio::join!(client.call("Test.sync", json!({})), async {
            let request = browser.next_request().await;
            for index in 0..overflow {
                browser
                    .send(json!({ "method": "Network.dataReceived", "params": { "index": index } }))
                    .await;
            }
            browser.send(json!({ "id": request["id"], "result": {} })).await;
            browser.send(json!({ "method": "Test.done", "params": {} })).await;
        });
        answer.expect("the sync call succeeds");

        let mut missed = 0;
        loop {
            match events.next().await {
                Ok(event) if event.method == "Test.done" => break,
                Ok(_) => {}
                Err(CdpError::EventsMissed(count)) => missed += count,
                Err(other) => panic!("unexpected error {other:?}"),
            }
        }
        assert!(missed > 0, "the subscriber should have missed events");
    }

    #[tokio::test]
    async fn frames_split_across_reads_are_joined() {
        let (mut writer, reader) = duplex(64);
        let mut reader = BufReader::new(reader);
        let writing = async {
            writer.write_all(b"{\"a\":").await.expect("written");
            writer.write_all(b"1}\0{\"b\":2}\0").await.expect("written");
        };
        let reading = async {
            let first = read_frame(&mut reader, MAX_MESSAGE).await.expect("readable");
            let second = read_frame(&mut reader, MAX_MESSAGE).await.expect("readable");
            (first, second)
        };
        let ((), (first, second)) = tokio::join!(writing, reading);
        assert_eq!(first.as_deref(), Some(&b"{\"a\":1}"[..]));
        assert_eq!(second.as_deref(), Some(&b"{\"b\":2}"[..]));
    }

    #[tokio::test]
    async fn a_message_over_the_limit_is_refused() {
        let (mut writer, reader) = duplex(64);
        let mut reader = BufReader::new(reader);
        let writing = async {
            writer.write_all(&[b'x'; 40]).await.expect("written");
            writer.write_all(&[NUL]).await.expect("written");
        };
        let reading = read_frame(&mut reader, 16);
        let ((), result) = tokio::join!(writing, reading);
        assert!(matches!(result, Err(CdpError::MessageTooLarge)), "got {result:?}");
    }

    #[tokio::test]
    async fn a_pipe_that_ends_between_messages_is_not_an_error() {
        let (writer, reader) = duplex(64);
        drop(writer);
        let mut reader = BufReader::new(reader);
        assert!(matches!(read_frame(&mut reader, MAX_MESSAGE).await, Ok(None)));
    }
}
