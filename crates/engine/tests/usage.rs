//! Reading the quota of the agents.

mod support;

use serde_json::json;
use support::*;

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
