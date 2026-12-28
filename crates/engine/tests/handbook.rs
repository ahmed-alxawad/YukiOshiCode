//! The handbook methods: a search and a read by id, for the owner and for agents.

mod support;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::Peer;

#[tokio::test]
async fn search_returns_at_most_three_records_as_text() {
    let h = Harness::new().await;
    let answer = h
        .call("handbook.search", json!({ "query": "resume the last codex session" }))
        .await
        .unwrap();
    let ids = answer["ids"].as_array().expect("ids");
    assert!(!ids.is_empty() && ids.len() <= 3, "{answer}");
    assert!(answer["text"].as_str().unwrap_or("").contains("codex"), "{answer}");
}

#[tokio::test]
async fn get_returns_the_whole_record_and_an_unknown_id_is_not_found() {
    let h = Harness::new().await;
    let record = h.call("handbook.get", json!({ "id": "claude-stop" })).await.unwrap();
    assert_eq!(record["command"], "claude stop <id>");
    let missing = h.call("handbook.get", json!({ "id": "no-such-entry" })).await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn an_agent_child_may_read_the_handbook() {
    let h = Harness::new().await;
    let child = Peer { pid: Some(1), is_agent_child: true };
    let answer = h.call_as(child, "handbook.search", json!({ "query": "stop a claude job" })).await;
    assert!(answer.is_ok(), "{answer:?}");
}
