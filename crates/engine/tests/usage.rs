//! Reading the quota of the agents.

mod support;

use std::{sync::atomic::Ordering, time::Duration};

use serde_json::json;
use support::*;
use tokio::sync::watch;
use yukioshi_agent_protocol::{Handler, Peer, Reply};

#[tokio::test]
async fn an_agent_whose_quota_cannot_be_read_is_listed_with_the_reason() {
    let h = Harness::new().await;
    let reports = h.call("usage.get", json!({})).await.unwrap();
    let claude = reports
        .as_array()
        .unwrap()
        .iter()
        .find(|report| report["agent"] == "claude")
        .expect("the agent is listed even though its quota is unknown");
    assert!(claude["windows"].as_array().unwrap().is_empty(), "{claude}");
    assert!(claude["note"].as_str().unwrap().starts_with("not read: "), "{claude}");
}

#[tokio::test]
async fn a_concurrent_usage_get_shares_a_slow_in_flight_check() {
    let h = Harness::new().await;
    let (release, gate) = watch::channel(false);
    *h.adapter.slow_usage.lock().unwrap() = Some(gate);
    h.report_quota(74.0, None);

    // `plan.preview` times out after PLAN_WAIT (3s) without aborting the background usage read.
    h.call("plan.preview", json!({})).await.unwrap();
    let planned = h.last_plan_usage();
    assert_eq!(planned.len(), 1);
    assert!(
        planned[0].note.as_deref().is_some_and(|n| n.starts_with("not read: ")),
        "plan got an unread report while the check was still running: {planned:?}"
    );
    assert_eq!(h.adapter.usage_calls.load(Ordering::SeqCst), 1);

    // A concurrent `usage.get` joins the single in-flight check rather than starting a second one.
    let engine = h.engine.clone();
    let get = tokio::spawn(async move {
        match engine.call(&Peer::default(), "usage.get", json!({})).await.unwrap() {
            Reply::Value(value) | Reply::Stream(value, _) => value,
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(h.adapter.usage_calls.load(Ordering::SeqCst), 1);

    let _ = release.send(true);
    let reports = soon(get).await.unwrap();
    let claude = reports
        .as_array()
        .unwrap()
        .iter()
        .find(|report| report["agent"] == "claude")
        .expect("claude report");
    assert_eq!(claude["windows"][0]["percent_left"], 74.0, "{claude}");
    assert!(claude["note"].is_null(), "{claude}");
    assert_eq!(h.adapter.usage_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn usage_get_waits_past_ten_seconds_for_a_slow_agent() {
    let h = Harness::new().await;
    let (release, gate) = watch::channel(false);
    *h.adapter.slow_usage.lock().unwrap() = Some(gate);
    h.report_quota(74.0, None);

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10_200)).await;
        let _ = release.send(true);
    });

    let reports = match h.engine.call(&Peer::default(), "usage.get", json!({})).await.unwrap() {
        Reply::Value(value) | Reply::Stream(value, _) => value,
    };
    let claude = reports
        .as_array()
        .unwrap()
        .iter()
        .find(|report| report["agent"] == "claude")
        .expect("claude report");
    assert_eq!(claude["windows"][0]["percent_left"], 74.0, "{claude}");
    assert!(claude["note"].is_null(), "{claude}");
}

#[tokio::test]
async fn a_crashed_usage_check_does_not_block_the_next_one() {
    let h = Harness::new().await;
    h.report_quota(74.0, None);
    h.adapter.crash_usage.store(true, Ordering::SeqCst);

    let crashed = h.call("usage.get", json!({})).await.unwrap();
    assert_eq!(crashed[0]["note"], "not read: usage check stopped", "{crashed}");

    let reports = h.call("usage.get", json!({})).await.unwrap();
    assert_eq!(reports[0]["windows"][0]["percent_left"], 74.0, "{reports}");
}
