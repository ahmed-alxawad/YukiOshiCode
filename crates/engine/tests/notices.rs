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
