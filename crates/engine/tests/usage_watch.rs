//! `usage.watch`: the open windows that hear of the usage of the agents as it changes. Fake agents only.

mod support;

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use support::*;
use tokio::sync::mpsc;
use yukioshi_agent_protocol::*;
#[cfg(unix)]
use yukioshi_agent_transport::{Endpoint, serve};

/// Opens a watch on the engine and gives back the first answer and the events.
async fn watch(h: &Harness) -> (Value, mpsc::Receiver<Value>) {
    match soon(h.engine.call(&Peer::default(), "usage.watch", json!({"on": true}))).await {
        Ok(Reply::Stream(first, events)) => (first, events),
        _ => panic!("usage.watch does not answer as a stream"),
    }
}

/// Waits for the next event of a kind, skipping the others.
async fn next_of(events: &mut mpsc::Receiver<Value>, kind: &str) -> Value {
    loop {
        let event = soon(events.recv()).await.expect("the watch ended");
        if event["$notify"] == kind {
            return event;
        }
    }
}

/// Waits for the next usage.changed event that the test is looking for, skipping the earlier ones.
async fn next_changed(
    events: &mut mpsc::Receiver<Value>,
    looking_for: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let event = next_of(events, "usage.changed").await;
        if looking_for(&event) {
            return event;
        }
    }
}

/// Moves the running clock past the poll interval of an idle agent, so that the poller reads again.
async fn ten_minutes(h: &Harness) {
    h.pass(10).await;
}

#[cfg(unix)]
#[tokio::test]
async fn usage_watch_answers_through_the_real_transport() {
    let h = Harness::new().await;
    h.report_quota(80.0, None);
    let socket = h.folder.path().join("usage.sock");
    let server = serve(Endpoint::Path(socket.clone()), h.engine.clone()).await.unwrap();

    // A separate program is the caller, so that the backend does not take it for its own child: the
    // shell starts it in the background and exits, so the program is reparented and no agent child.
    let out = h.folder.path().join("answer.json");
    let script = r#"
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
f = s.makefile("rw")
def call(i, method, params):
    f.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params}) + "\n")
    f.flush()
    while True:
        line = json.loads(f.readline())
        if line.get("id") == i:
            return line
call(0, "hello", {"protocol_version": 1})
print(json.dumps(call(1, "usage.watch", {"on": True})), flush=True)
"#;
    let command = format!(
        "python3 -I -c '{}' '{}' > '{}' 2>&1 &",
        script.replace('\'', "'\\''"),
        socket.display(),
        out.display()
    );
    let status = std::process::Command::new("sh").arg("-c").arg(command).status().unwrap();
    assert!(status.success());
    let answer: Value = soon(async {
        loop {
            let text = std::fs::read_to_string(&out).unwrap_or_default();
            if let Some(line) = text.lines().next() {
                break serde_json::from_str::<Value>(line).unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    let reports = &answer["result"]["reports"];
    assert_eq!(reports[0]["agent"], "claude", "{answer}");
    assert_eq!(reports[0]["windows"][0]["percent_left"], 80.0, "{answer}");
    assert!(answer["result"]["costs"].is_array(), "{answer}");
    server.stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_change_reaches_the_real_transport_as_a_notification() {
    let h = Harness::new().await;
    h.report_quota(80.0, None);
    let socket = h.folder.path().join("changes.sock");
    let server = serve(Endpoint::Path(socket.clone()), h.engine.clone()).await.unwrap();

    // The lines the program gets are kept as they are sent; it stops at the change to 60 percent.
    let out = h.folder.path().join("changes.jsonl");
    let script = r#"
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
f = s.makefile("rw")
def call(i, method, params):
    f.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params}) + "\n")
    f.flush()
    while True:
        raw = f.readline()
        if json.loads(raw).get("id") == i:
            return raw
call(0, "hello", {"protocol_version": 1})
print(call(1, "usage.watch", {"on": True}).rstrip("\n"), flush=True)
for raw in f:
    print(raw.rstrip("\n"), flush=True)
    msg = json.loads(raw)
    if msg.get("method") == "usage.changed" and msg["params"]["reports"][0]["windows"][0]["percent_left"] == 60:
        break
"#;
    let command = format!(
        "python3 -I -c '{}' '{}' > '{}' 2>&1 &",
        script.replace('\'', "'\\''"),
        socket.display(),
        out.display()
    );
    let status = std::process::Command::new("sh").arg("-c").arg(command).status().unwrap();
    assert!(status.success());
    let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<String>>();
    let first = soon(async {
        loop {
            let text = std::fs::read_to_string(&out).unwrap_or_default();
            if let Some(line) = text.lines().next() {
                break line.to_owned();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(first.contains("\"result\""), "{first}");

    h.report_quota(60.0, None);
    h.pass(10).await;
    let heard = soon(async {
        loop {
            let text = std::fs::read_to_string(&out).unwrap_or_default();
            let found = lines(&text).into_iter().find(|line| {
                serde_json::from_str::<Value>(line).is_ok_and(|v| {
                    v["method"] == "usage.changed"
                        && v["params"]["reports"][0]["windows"][0]["percent_left"] == 60.0
                })
            });
            if let Some(line) = found {
                break line;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(heard.contains("\"method\":\"usage.changed\""), "{heard}");
    assert!(!heard.contains("\"$notify\""), "{heard}");
    server.stop().await.unwrap();
}

#[tokio::test]
async fn a_sent_notice_is_not_sent_again_after_a_restart() {
    let h = Harness::new().await;
    let reset = h.now() + 60 * 60_000;
    h.report_quota(15.0, Some(reset));
    let (_, mut events) = watch(&h).await;
    let notice = next_of(&mut events, "usage.notice").await;
    assert_eq!(notice["level"], "20", "{notice}");

    // The same reset period after the restart: the "20" notice is kept, so only the next level is sent.
    let h = h.restart().await;
    h.report_quota(15.0, Some(reset));
    let (_, mut events) = watch(&h).await;
    h.report_quota(4.0, Some(reset));
    ten_minutes(&h).await;
    let notice = next_of(&mut events, "usage.notice").await;
    assert_eq!(notice["level"], "5", "{notice}");
}

#[tokio::test]
async fn a_change_reaches_every_watcher_and_a_closed_watch_is_off() {
    let h = Harness::new().await;
    h.report_quota(80.0, None);
    let (_, mut first) = watch(&h).await;
    let (_, mut second) = watch(&h).await;
    assert_eq!(h.engine.usage_watchers(), 2);

    h.report_quota(60.0, None);
    ten_minutes(&h).await;
    let heard =
        next_changed(&mut first, |e| e["reports"][0]["windows"][0]["percent_left"] == 60.0).await;
    assert_eq!(heard["reports"][0]["windows"][0]["percent_left"], 60.0, "{heard}");
    let heard =
        next_changed(&mut second, |e| e["reports"][0]["windows"][0]["percent_left"] == 60.0).await;
    assert_eq!(heard["reports"][0]["windows"][0]["percent_left"], 60.0, "{heard}");

    drop(first);
    soon(async {
        while h.engine.usage_watchers() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_failed_read_keeps_the_old_windows_and_says_why() {
    let h = Harness::new().await;
    h.report_quota(80.0, None);
    let (_, mut events) = watch(&h).await;

    *h.adapter.usage.lock().unwrap() = None;
    ten_minutes(&h).await;
    let heard = next_changed(&mut events, |e| e["reports"][0]["error"].is_string()).await;
    let claude = &heard["reports"][0];
    assert_eq!(claude["windows"][0]["percent_left"], 80.0, "{heard}");
    assert!(claude["error"].as_str().is_some_and(|e| !e.is_empty()), "{heard}");
}

#[tokio::test]
async fn a_notice_is_sent_once_per_level_and_reset_period() {
    let h = Harness::new().await;
    let reset = h.now() + 60 * 60_000;
    h.report_quota(15.0, Some(reset));
    let (_, mut events) = watch(&h).await;
    let notice = next_of(&mut events, "usage.notice").await;
    assert_eq!(notice["level"], "20", "{notice}");

    // The same level in the same reset period is not told again.
    h.report_quota(14.0, Some(reset));
    ten_minutes(&h).await;
    h.report_quota(4.0, Some(reset));
    ten_minutes(&h).await;
    let notice = next_of(&mut events, "usage.notice").await;
    assert_eq!(notice["level"], "5", "{notice}");
}

#[tokio::test]
async fn a_report_without_windows_is_unknown_not_guessed() {
    let h = Harness::new().await;
    *h.adapter.usage.lock().unwrap() = Some(UsageReport {
        agent: AgentKind::Claude,
        windows: Vec::new(),
        fetched: h.now(),
        source: "test".into(),
        note: None,
    });
    let (first, _events) = watch(&h).await;
    let claude =
        first["reports"].as_array().unwrap().iter().find(|r| r["agent"] == "claude").unwrap();
    assert!(claude["windows"].as_array().unwrap().is_empty(), "{first}");
}

#[tokio::test]
async fn an_agent_child_may_not_watch_the_usage() {
    let h = Harness::new().await;
    let child = Peer { pid: None, is_agent_child: true };
    let refused = h.engine.call(&child, "usage.watch", json!({"on": true})).await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_clock_jump_causes_no_burst_of_readings() {
    let h = Harness::new().await;
    h.report_quota(80.0, Some(h.now() + 60_000));
    let (_, _events) = watch(&h).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);
    h.set_clock(h.now() + 90 * 24 * 60 * 60_000);
    h.settle().await;
    let after = h.adapter.usage_calls.load(Ordering::SeqCst);
    assert!(after - before <= 1, "a clock jump read the usage {} times", after - before);
}

#[tokio::test]
async fn a_passed_reset_time_causes_one_reading_at_once() {
    let h = Harness::new().await;
    let reset = h.now() + 3 * 60_000;
    h.report_quota(80.0, Some(reset));
    let (_, _events) = watch(&h).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);
    // More than the gap after the last reading, and past the reset time on the wall clock.
    h.pass(2).await;
    h.set_clock(reset + 1_000);
    soon(async {
        while h.adapter.usage_calls.load(Ordering::SeqCst) == before {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    h.settle().await;
    let after = h.adapter.usage_calls.load(Ordering::SeqCst);
    assert_eq!(after - before, 1, "the passed reset caused {} readings", after - before);
}

/// What a `rate_limit_event` of a running agent gives: one window at a percent left.
fn event_report(percent_left: f32) -> EventBody {
    EventBody::Usage(UsageReport {
        agent: AgentKind::Claude,
        windows: vec![UsageWindow {
            name: "5 hours".into(),
            percent_left,
            resets_at: None,
            minutes: Some(300),
            model: None,
        }],
        fetched: 0,
        source: "rate_limit_event".into(),
        note: None,
    })
}

#[tokio::test]
async fn a_running_agents_own_event_is_counted_at_once() {
    let mut h = Harness::new().await;
    let spec = h.spec("task");
    let (_, agent) = h.working(spec).await;
    h.report_quota(80.0, None);
    let (_, mut events) = watch(&h).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);

    agent.emit(event_report(35.0)).await;
    let heard =
        next_changed(&mut events, |e| e["reports"][0]["windows"][0]["percent_left"] == 35.0).await;
    assert_eq!(heard["reports"][0]["windows"][0]["percent_left"], 35.0, "{heard}");
    assert_eq!(h.adapter.usage_calls.load(Ordering::SeqCst), before, "the event made a reading");
}

#[tokio::test]
async fn a_report_event_without_windows_is_not_a_value() {
    let mut h = Harness::new().await;
    let spec = h.spec("task");
    let (_, agent) = h.working(spec).await;
    h.report_quota(80.0, None);
    let (first, _events) = watch(&h).await;

    agent
        .emit(EventBody::Usage(UsageReport {
            agent: AgentKind::Claude,
            windows: Vec::new(),
            fetched: 0,
            source: "rate_limit_event".into(),
            note: None,
        }))
        .await;
    let (later, _events) = watch(&h).await;
    assert_eq!(later["reports"], first["reports"], "an empty event replaced the windows");
}

#[tokio::test]
async fn a_limit_message_asks_for_a_reading_at_once() {
    let mut h = Harness::new().await;
    let spec = h.spec("task");
    let (_, agent) = h.working(spec).await;
    h.report_quota(80.0, None);
    let (_, _events) = watch(&h).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);

    h.limit_without_reset(&agent).await;
    soon(async {
        while h.adapter.usage_calls.load(Ordering::SeqCst) == before {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let after = h.adapter.usage_calls.load(Ordering::SeqCst);
    assert_eq!(after - before, 1, "the limit message caused {} readings", after - before);
}

#[tokio::test]
async fn a_running_agent_is_read_at_the_busy_interval_and_an_idle_one_is_not() {
    let mut h = Harness::new().await;
    h.report_quota(80.0, None);
    let (_, _events) = watch(&h).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);
    h.pass(2).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        h.adapter.usage_calls.load(Ordering::SeqCst),
        before,
        "an idle agent was read after 2 minutes"
    );

    let spec = h.spec("task");
    let (_, _agent) = h.working(spec).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);
    h.pass(2).await;
    soon(async {
        while h.adapter.usage_calls.load(Ordering::SeqCst) == before {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_running_job_is_read_without_a_window_and_the_reading_stops_with_it() {
    let mut h = Harness::new().await;
    h.report_quota(80.0, None);
    let spec = h.spec("task");
    let (job, _agent) = h.working(spec).await;
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);
    h.pass(2).await;
    soon(async {
        while h.adapter.usage_calls.load(Ordering::SeqCst) == before {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;

    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    h.until(&job.id, JobState::Stopped).await;
    // The poller sees that nothing runs and no window is open: it stops, however long time passes.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let after_stop = h.adapter.usage_calls.load(Ordering::SeqCst);
    h.pass(30).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        h.adapter.usage_calls.load(Ordering::SeqCst),
        after_stop,
        "the usage was read after the job ended and no window was open"
    );
}

#[tokio::test]
async fn an_idle_agent_without_a_window_is_not_read() {
    let h = Harness::new().await;
    h.report_quota(80.0, None);
    let before = h.adapter.usage_calls.load(Ordering::SeqCst);
    h.pass(30).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(h.adapter.usage_calls.load(Ordering::SeqCst), before, "an idle agent was read");
}

#[tokio::test]
async fn a_back_notice_is_sent_after_a_restart_when_the_window_was_low() {
    let h = Harness::new().await;
    let reset = h.now() + 60 * 60_000;
    h.report_quota(15.0, Some(reset));
    let (_, mut events) = watch(&h).await;
    let notice = next_of(&mut events, "usage.notice").await;
    assert_eq!(notice["level"], "20", "{notice}");

    // The backend restarts; the window has reset and is fine again. The "back" notice is still owed.
    let h = h.restart().await;
    h.report_quota(100.0, Some(reset + 5 * 60 * 60_000));
    let (_, mut events) = watch(&h).await;
    let notice = next_of(&mut events, "usage.notice").await;
    assert_eq!(notice["level"], "back", "{notice}");
}

#[tokio::test]
async fn a_fresh_usage_read_reaches_the_watch() {
    let h = Harness::new().await;
    h.report_quota(80.0, None);
    let (_, mut events) = watch(&h).await;
    h.report_quota(42.0, None);
    // No time passes, so the poller does not read: only the call can tell the watch.
    h.call("usage.get", json!({"agent": "claude", "fresh": true})).await.expect("usage");
    next_changed(&mut events, |event| event.to_string().contains("42")).await;
}
