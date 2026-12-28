//! `events.subscribe`.

mod support;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

#[tokio::test]
async fn replay_goes_on_live_without_gaps_or_repeats() {
    let mut h = Harness::new().await;
    let spec = h.spec("one");
    let (_, one) = h.working(spec).await;
    let mut spec = h.spec("two");
    spec["session"] = json!("fresh");
    let (_, two) = h.working(spec).await;
    for number in 0..300 {
        one.emit(EventBody::Message { text: format!("a{number}") }).await;
        two.emit(EventBody::Message { text: format!("b{number}") }).await;
    }
    let mut events = h.events(json!({"after": 0})).await;
    one.emit(EventBody::Message { text: "last".into() }).await;
    let mut seq = 0;
    loop {
        let event = soon(events.recv()).await.unwrap();
        assert_eq!(event["seq"].as_u64().unwrap(), seq + 1, "{event}");
        seq += 1;
        if event["text"] == "last" {
            break;
        }
    }
}

#[tokio::test]
async fn a_slow_subscriber_is_told_that_it_missed_events() {
    let mut h = Harness::new().await;
    let spec = h.spec("talk");
    let (job, agent) = h.working(spec).await;
    let mut slow = h.events(json!({})).await;
    // Proof that it is live.
    soon(slow.recv()).await.unwrap();
    for number in 0..3000 {
        agent.emit(EventBody::Message { text: number.to_string() }).await;
    }
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    let mut last = 0;
    let marker = loop {
        let event = soon(slow.recv()).await.expect("the stream ended without a word");
        if event["job"] == "" {
            break event;
        }
        last = event["seq"].as_u64().unwrap();
    };
    assert_eq!(marker["seq"], last);
    assert!(marker["text"].as_str().unwrap().contains(&format!("after = {last}")));

    let mut again = h.events(json!({"after": last})).await;
    assert_eq!(soon(again.recv()).await.unwrap()["seq"], last + 1);
}
