//! `job.rename` changes the title of a job and nothing else. Only the user's own client may do it,
//! the title is stored and shown masked, and a finished job that has left memory can be renamed.

mod support;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

fn child() -> Peer {
    Peer { is_agent_child: true, ..Peer::default() }
}

fn stored_title(h: &Harness, job: &str) -> Option<String> {
    let records = h.store.load().unwrap().0;
    records.into_iter().find(|record| record.info.id == job).and_then(|record| record.info.title)
}

#[tokio::test]
async fn the_user_renames_a_job_and_the_title_is_stored_and_shown_masked() {
    let h = Harness::new().await;
    let job = h.start("a task").await;
    let reply = h
        .call("job.rename", json!({"job": job.id, "title": "  rename with hunter2 here  "}))
        .await
        .unwrap();
    let renamed: JobInfo = serde_json::from_value(reply).unwrap();
    assert_eq!(renamed.title.as_deref(), Some("rename with [REDACTED] here"));
    assert_eq!(h.get(&job.id).await.title.as_deref(), Some("rename with [REDACTED] here"));
    assert_eq!(stored_title(&h, &job.id).as_deref(), Some("rename with [REDACTED] here"));
}

#[tokio::test]
async fn an_empty_or_over_long_title_is_refused_and_changes_nothing() {
    let h = Harness::new().await;
    let job = h.start("a task").await;
    for title in ["", "   ", &"x".repeat(201)] {
        let error = h
            .call("job.rename", json!({"job": job.id, "title": title}))
            .await
            .expect_err("the title is invalid");
        assert_eq!(error.code, RpcError::INVALID_PARAMS, "{title:?}");
    }
    assert_eq!(h.get(&job.id).await.title, job.title);
    let longest = "x".repeat(200);
    h.call("job.rename", json!({"job": job.id, "title": longest})).await.unwrap();
}

#[tokio::test]
async fn an_agent_child_may_not_rename_a_job() {
    let h = Harness::new().await;
    let job = h.start("a task").await;
    let error = h
        .call_as(child(), "job.rename", json!({"job": job.id, "title": "mine"}))
        .await
        .expect_err("an agent may not rename");
    assert_eq!(error.code, RpcError::NOT_ALLOWED);
    assert_eq!(h.get(&job.id).await.title, job.title);
}

#[tokio::test]
async fn a_finished_job_that_left_memory_is_renamed() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("start")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.pass(6).await;
    h.until(&job.id, JobState::Done).await;
    let h = h.restart().await;
    h.pass(20).await;

    h.call("job.rename", json!({"job": job.id, "title": "later name"})).await.unwrap();
    assert_eq!(h.get(&job.id).await.title.as_deref(), Some("later name"));
    assert_eq!(stored_title(&h, &job.id).as_deref(), Some("later name"));
    assert_eq!(h.get(&job.id).await.state, JobState::Done);
}

#[tokio::test]
async fn a_store_that_refuses_the_title_changes_nothing() {
    let h = Harness::new().await;
    let job = h.start("a task").await;
    *h.store.fail_saves.lock().unwrap() = true;
    let error = h
        .call("job.rename", json!({"job": job.id, "title": "refused"}))
        .await
        .expect_err("the store refused");
    assert_eq!(error.code, RpcError::INTERNAL);
    *h.store.fail_saves.lock().unwrap() = false;
    assert_eq!(h.get(&job.id).await.title, job.title);
}
