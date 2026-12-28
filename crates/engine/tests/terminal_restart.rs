//! What a backend does with jobs whose agent may still run in a terminal after a restart.

mod support;

use std::sync::atomic::Ordering;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

#[tokio::test]
async fn a_job_whose_agent_is_open_in_a_terminal_is_not_resumed_at_start() {
    let mut h = Harness::new().await;
    let spec = h.spec("work");
    let (job, _agent) = h.working(spec).await;
    h.terminal_open.store(true, Ordering::SeqCst);

    let h = h.crash().await;
    h.settle().await;

    let info = h.get(&job.id).await;
    assert_eq!(info.state, JobState::Idle);
    assert!(h.stored(&job.id).iter().any(|event| event["type"] == "notice"));
}

#[tokio::test]
async fn a_new_job_that_would_resume_a_session_open_in_a_terminal_waits() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("first")).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    h.terminal_open.store(true, Ordering::SeqCst);

    // The folder's last session is the one the stopped job had, and a terminal has it open.
    let second = h.start("second").await;
    h.settle().await;
    assert_eq!(h.get(&second.id).await.state, JobState::Idle);
    assert!(h.no_session_within(std::time::Duration::from_millis(200)).await);
    assert!(h.stored(&second.id).iter().any(|event| event["type"] == "notice"));
}

/// From the hand-over of a job's session to its terminal, the job takes no send and no resume: the
/// terminal is still starting, and its record does not exist yet. Once the terminal has the
/// session, the terminals refuse it; once the terminal is closed, the job goes on.
#[tokio::test]
async fn a_job_takes_no_send_while_its_terminal_is_being_opened() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("first")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let (started, started_rx) = tokio::sync::oneshot::channel();
    let (go, go_rx) = tokio::sync::oneshot::channel();
    *h.gate.gate.lock().unwrap() = Some((started, go_rx));
    let engine = h.engine.clone();
    let id = job.id.clone();
    let open = tokio::spawn(async move {
        let params = json!({"job": id, "cols": 80, "rows": 24});
        engine.call(&Peer::default(), "terminal.open", params).await
    });
    soon(started_rx).await.unwrap();

    let sent = h.call("job.send", json!({"job": job.id, "text": "more"})).await;
    assert_eq!(sent.unwrap_err().code, RpcError::WRONG_STATE);
    let resumed = h.call("job.resume", json!({"job": job.id})).await;
    assert_eq!(resumed.unwrap_err().code, RpcError::WRONG_STATE);

    go.send(()).unwrap();
    soon(open).await.unwrap().unwrap();
    let sent = h.call("job.send", json!({"job": job.id, "text": "more"})).await;
    assert_eq!(sent.unwrap_err().code, RpcError::WRONG_STATE, "the terminal has the session");

    h.terminal_open.store(false, Ordering::SeqCst);
    h.call("job.send", json!({"job": job.id, "text": "again"})).await.unwrap();
    let _resumed = h.agent().await;
}

/// A job that is claimed for a terminal hand-over is idle in the backend, with its session. A new
/// job that would continue the folder's session takes it over while the terminal is opened, so the
/// start is refused until the terminal is open.
#[tokio::test]
async fn a_job_start_takes_no_session_of_a_job_claimed_for_a_terminal() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("first")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let (started, started_rx) = tokio::sync::oneshot::channel();
    let (go, go_rx) = tokio::sync::oneshot::channel();
    *h.gate.gate.lock().unwrap() = Some((started, go_rx));
    let engine = h.engine.clone();
    let id = job.id.clone();
    let open = tokio::spawn(async move {
        let params = json!({"job": id, "cols": 80, "rows": 24});
        engine.call(&Peer::default(), "terminal.open", params).await
    });
    soon(started_rx).await.unwrap();

    // The default session of a new job is the folder's last one, which is the claimed job's.
    let started_job = h.call("job.start", h.spec("second")).await;
    assert_eq!(started_job.unwrap_err().code, RpcError::WRONG_STATE);
    assert!(h.no_session_within(std::time::Duration::from_millis(200)).await);

    go.send(()).unwrap();
    soon(open).await.unwrap().unwrap();
    h.terminal_open.store(false, Ordering::SeqCst);
}
