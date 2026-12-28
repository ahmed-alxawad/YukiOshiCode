//! Server-sent events in the TypeScript framing, and the `EventSource` seam for a later Rust event bus.
//!
//! The front proxies `/api/event` and the session log stream to the upstream unbuffered. The functions here are the
//! framing a Rust source would use: `server.connected` first, a heartbeat comment every 15 seconds, and the same
//! headers. Nothing is served with them until a Rust event bus exists.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use http_body::{Frame, SizeHint};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use hyper::{Response, StatusCode};
use tokio::sync::mpsc;
use tokio::time::{MissedTickBehavior, interval_at};

/// The heartbeat interval of the TypeScript event stream.
pub const HEARTBEAT: Duration = Duration::from_secs(15);
const HEARTBEAT_FRAME: &str = ": heartbeat\n\n";
/// Events queued for one stream before it is dropped, as the TypeScript subscriber capacity.
pub const SUBSCRIBER_CAPACITY: usize = 4096;

/// A source of events for a Rust-served event stream. `subscribe` returns a receiver of event objects; the stream
/// ends when the receiver is dropped or the source closes it.
pub trait EventSource: Send + Sync {
    fn subscribe(&self, types: Option<&[String]>) -> mpsc::Receiver<serde_json::Value>;
}

/// One event as a `data:` frame: JSON on one line, then a blank line.
pub fn event_frame(event: &serde_json::Value) -> Result<String, serde_json::Error> {
    Ok(format!("data: {}\n\n", serde_json::to_string(event)?))
}

/// The first frame of every stream, which tells the client its stream ID.
pub fn connected_frame(stream_id: &str) -> Result<String, serde_json::Error> {
    event_frame(&serde_json::json!({
        "id": format!("evt_{stream_id}"),
        "type": "server.connected",
        "data": { "stream": stream_id },
    }))
}

/// The headers of an event stream, as the TypeScript handler sets them.
pub fn stream_headers<B>(response: &mut Response<B>) {
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache, no-transform"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    headers.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
}

/// Serves a source as an event stream. The subscription is dropped when the client disconnects.
pub fn serve_events(
    source: Arc<dyn EventSource>,
    types: Option<Vec<String>>,
    stream_id: String,
) -> Response<Body> {
    let (sender, body) = channel_body();
    tokio::spawn(pump(source, types, stream_id, sender));
    let mut response = Response::new(Body::new(body));
    *response.status_mut() = StatusCode::OK;
    stream_headers(&mut response);
    response
}

async fn pump(
    source: Arc<dyn EventSource>,
    types: Option<Vec<String>>,
    stream_id: String,
    sender: mpsc::Sender<Bytes>,
) {
    let mut events = source.subscribe(types.as_deref());
    if !send_frame(&sender, connected_frame(&stream_id)).await {
        return;
    }
    let mut beat = interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
    beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { return };
                if !send_frame(&sender, event_frame(&event)).await {
                    return;
                }
            }
            _ = beat.tick() => {
                if sender.send(Bytes::from_static(HEARTBEAT_FRAME.as_bytes())).await.is_err() {
                    return;
                }
            }
            _ = sender.closed() => return,
        }
    }
}

async fn send_frame(
    sender: &mpsc::Sender<Bytes>,
    frame: Result<String, serde_json::Error>,
) -> bool {
    match frame {
        Ok(text) => sender.send(Bytes::from(text)).await.is_ok(),
        // An event that cannot be encoded is skipped, not sent half-written.
        Err(_) => true,
    }
}

/// A channel-backed body: each received chunk is one frame, and the body ends when the sender is dropped.
pub struct ChannelBody {
    receiver: mpsc::Receiver<Bytes>,
}

/// The sending half and a body that reads from it.
pub fn channel_body() -> (mpsc::Sender<Bytes>, ChannelBody) {
    let (sender, receiver) = mpsc::channel(64);
    (sender, ChannelBody { receiver })
}

impl http_body::Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.receiver.poll_recv(cx).map(|chunk| chunk.map(|bytes| Ok(Frame::data(bytes))))
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}
