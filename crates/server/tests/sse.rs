//! The `EventSource` seam: TypeScript framing, `server.connected` first, heartbeats every 15 seconds, and the
//! stream headers. A fake source stands in for the future Rust event bus.
use std::sync::Arc;
use std::time::Duration;

use http_body_util::BodyExt;
use tokio::sync::mpsc;
use yukioshi_server::sse::{EventSource, serve_events};

struct FakeSource {
    events: std::sync::Mutex<Option<mpsc::Receiver<serde_json::Value>>>,
    requested_types: std::sync::Mutex<Option<Vec<String>>>,
}

impl EventSource for FakeSource {
    fn subscribe(&self, types: Option<&[String]>) -> mpsc::Receiver<serde_json::Value> {
        if let Ok(mut requested) = self.requested_types.lock() {
            *requested = types.map(<[String]>::to_vec);
        }
        self.events
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .unwrap_or_else(|| mpsc::channel(1).1)
    }
}

async fn next_text<B>(body: &mut B) -> String
where
    B: http_body::Body<Data = bytes::Bytes> + Unpin,
    B::Error: std::fmt::Debug,
{
    let frame = tokio::time::timeout(Duration::from_secs(60), body.frame())
        .await
        .expect("a frame arrives")
        .expect("body not ended")
        .expect("frame ok");
    match frame.into_data() {
        Ok(data) => String::from_utf8_lossy(&data).into_owned(),
        Err(_) => String::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn events_are_framed_and_heartbeats_follow_every_fifteen_seconds() {
    let (sender, receiver) = mpsc::channel(8);
    let source = Arc::new(FakeSource {
        events: std::sync::Mutex::new(Some(receiver)),
        requested_types: std::sync::Mutex::new(None),
    });
    let mut response = serve_events(
        source.clone(),
        Some(vec!["session.updated".to_owned()]),
        "stream-1".to_owned(),
    );
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["cache-control"], "no-cache, no-transform");
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");

    let body = response.body_mut();
    let connected = next_text(body).await;
    assert!(connected.starts_with("data: {"), "frame is data: {connected}");
    assert!(connected.contains("\"type\":\"server.connected\""));
    assert!(connected.contains("\"stream\":\"stream-1\""));
    assert!(connected.ends_with("\n\n"));

    sender
        .send(serde_json::json!({ "id": "evt_1", "type": "session.updated", "data": { "n": 1 } }))
        .await
        .expect("send event");
    assert_eq!(next_text(body).await, format!("data: {}\n\n", event_json()));

    let beat = next_text(body).await;
    assert_eq!(beat, ": heartbeat\n\n");
    let recorded = source.requested_types.lock().map(|value| value.clone()).unwrap_or(None);
    assert_eq!(
        recorded,
        Some(vec!["session.updated".to_owned()]),
        "the types filter reaches the source"
    );
}

fn event_json() -> String {
    let event = serde_json::json!({ "id": "evt_1", "type": "session.updated", "data": { "n": 1 } });
    serde_json::to_string(&event).unwrap_or_default()
}

#[tokio::test(start_paused = true)]
async fn a_closed_source_ends_the_stream_after_the_connected_frame() {
    let (sender, receiver) = mpsc::channel::<serde_json::Value>(1);
    let source = Arc::new(FakeSource {
        events: std::sync::Mutex::new(Some(receiver)),
        requested_types: std::sync::Mutex::new(None),
    });
    drop(sender);
    let mut response = serve_events(source, None, "stream-2".to_owned());
    let body = response.body_mut();
    let connected = next_text(body).await;
    assert!(connected.contains("server.connected"));
    let end = tokio::time::timeout(Duration::from_secs(60), body.frame()).await.expect("ends");
    assert!(end.is_none(), "the stream ends when the source closes");
}
