//! Notices for the moments when someone may be waiting for a job.

mod support;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

fn notices(h: &Harness, job: &str) -> Vec<String> {
    h.stored(job)
        .iter()
        .filter(|event| event["type"] == "notice")
        .map(|event| event["text"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_job_that_waits_for_an_answer_or_finishes_gives_one_notice_each() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("build");
    spec["policy"] = json!({"rules": [
        {"action": "command", "pattern": "git *", "effect": "allow"},
    ]});
    let (job, mut agent) = h.working(spec).await;
    agent.ask("1", "make").await;
    h.until(&job.id, JobState::Waiting).await;
    h.call("job.answer", json!({"job": job.id, "request": "1", "answer": {"decision": "allow"}}))
        .await
        .unwrap();
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));

    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.pass(6).await;
    agent.closed().await;
    h.until(&job.id, JobState::Done).await;

    assert_eq!(
        notices(&h, &job.id),
        [format!("job {} waits for your answer", job.id), format!("job {} has finished", job.id)]
    );
}

#[tokio::test]
async fn a_long_session_gets_one_notice_about_starting_fresh() {
    // The same number as the engine's threshold for a long session.
    const LONG_SESSION_TURNS: u32 = 30;
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("turn 1")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    for turn in 2..=LONG_SESSION_TURNS {
        h.call("job.send", json!({"job": job.id, "text": format!("turn {turn}")})).await.unwrap();
        assert!(matches!(agent.said().await, Said::Send(..)));
        agent.turn_end(Outcome::Done, None).await;
        h.until(&job.id, JobState::Idle).await;
    }
    h.settle().await;
    let found = notices(&h, &job.id);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("30 turns") && found[0].contains("fresh"), "{}", found[0]);

    h.call("job.send", json!({"job": job.id, "text": "one more"})).await.unwrap();
    agent.said().await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.settle().await;
    assert_eq!(notices(&h, &job.id).len(), 1);
}
