//! The job queue can be paused: nothing waiting starts, a message does not begin a turn, and the
//! state survives a restart. Only the user's own client may pause or resume it.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::*;
use yukioshi_agent_jobtools::{client, guard::Limits};
use yukioshi_agent_protocol::*;

const SHORT: Duration = Duration::from_millis(300);

async fn pause(h: &Harness) {
    let reply = h.call("jobs.pause", json!({})).await.expect("the user may pause the queue");
    assert_eq!(reply, json!({"queue_paused": true}));
}

async fn resume(h: &Harness) {
    let reply = h.call("jobs.resume_queue", json!({})).await.expect("the user may resume");
    assert_eq!(reply, json!({"queue_paused": false}));
}

/// What `hello` says about the queue, read the way the transport reads it.
fn hello_says_paused(h: &Harness) -> bool {
    let facts = Handler::hello_extras(&*h.engine);
    facts["queue_paused"] == Value::Bool(true)
}

fn child() -> Peer {
    Peer { is_agent_child: true, ..Peer::default() }
}

#[tokio::test]
async fn a_queued_job_does_not_start_while_paused_and_starts_on_resume() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    pause(&h).await;
    assert!(hello_says_paused(&h), "hello carries the pause");

    let job = h.start("waits for the resume").await;
    assert_eq!(job.state, JobState::Queued);
    assert!(h.no_session_within(SHORT).await, "a paused queue opened a session");
    assert_eq!(h.get(&job.id).await.state, JobState::Queued);

    resume(&h).await;
    assert!(!hello_says_paused(&h));
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("waits for the resume"));
    h.until(&job.id, JobState::Working).await;
}

#[tokio::test]
async fn a_message_does_not_begin_a_turn_while_paused() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let (job, mut agent) = h.working(h.spec("first")).await;

    // A message for the running turn waits: it is not put into the session.
    pause(&h).await;
    h.call("job.send", json!({"job": job.id, "text": "running message"})).await.unwrap();
    assert!(agent.heard_within(SHORT).await.is_none(), "a message went into a paused session");

    // The running turn goes on to its end, and the message does not start a new turn.
    agent.turn_end(Outcome::Done, None).await;
    tokio::time::sleep(SHORT).await;
    assert_eq!(h.get(&job.id).await.state, JobState::Queued);
    assert!(agent.heard_within(SHORT).await.is_none(), "a turn began while paused");

    resume(&h).await;
    assert!(agent.told().await.contains("running message"));
    h.until(&job.id, JobState::Working).await;

    // An idle job: a message while paused waits in the queue, then goes in on resume.
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    pause(&h).await;
    h.call("job.send", json!({"job": job.id, "text": "idle message"})).await.unwrap();
    tokio::time::sleep(SHORT).await;
    assert_eq!(h.get(&job.id).await.state, JobState::Queued, "an idle job began a turn");
    assert!(agent.heard_within(SHORT).await.is_none(), "a message began a turn while paused");

    resume(&h).await;
    assert!(agent.told().await.contains("idle message"));
}

#[tokio::test]
async fn the_pause_survives_a_restart_and_a_damaged_state_stays_paused() {
    let h = Harness::new().await;
    pause(&h).await;
    let h = h.restart().await;
    assert!(hello_says_paused(&h), "the pause did not survive a restart");

    let mut h = h;
    h.report_quota(100.0, None);
    let job = h.start("after the restart").await;
    assert_eq!(job.state, JobState::Queued);
    assert!(h.no_session_within(SHORT).await, "a restarted paused queue opened a session");

    // A state file that cannot be read must not unpause the queue.
    *h.store.queue_damaged.lock().unwrap() = true;
    let h = h.restart().await;
    assert!(hello_says_paused(&h), "an unreadable state file unpaused the queue");

    resume(&h).await;
    let h = h.restart().await;
    assert!(!hello_says_paused(&h), "the resume did not survive a restart");
}

#[tokio::test]
async fn an_agent_child_is_refused_pause_resume_and_watch() {
    let h = Harness::new().await;
    for method in ["jobs.pause", "jobs.resume_queue"] {
        let error = h.call_as(child(), method, json!({})).await.expect_err("refused");
        assert_eq!(error.code, RpcError::NOT_ALLOWED, "{method}");
    }
    let peer = child();
    let refused = soon(h.engine.call(&peer, "jobs.watch_queue", json!({}))).await;
    assert!(refused.is_err(), "an agent watched the queue");
    assert!(!hello_says_paused(&h), "a refused pause changed the queue");
}

#[tokio::test]
async fn a_second_watcher_gets_the_pause_event() {
    let h = Harness::new().await;
    let mut watchers = Vec::new();
    for _ in 0..2 {
        let Reply::Stream(first, changes) =
            soon(h.engine.call(&Peer::default(), "jobs.watch_queue", json!({}))).await.unwrap()
        else {
            panic!("jobs.watch_queue answers as a stream");
        };
        assert_eq!(first, json!({"queue_paused": false}));
        watchers.push(changes);
    }
    pause(&h).await;
    for changes in &mut watchers {
        let heard = soon(changes.recv()).await.expect("the watcher hears the pause");
        assert_eq!(heard, json!({"queue_paused": true}));
    }
    resume(&h).await;
    for changes in &mut watchers {
        let heard = soon(changes.recv()).await.expect("the watcher hears the resume");
        assert_eq!(heard, json!({"queue_paused": false}));
    }
}

#[tokio::test]
async fn a_store_that_cannot_save_the_state_refuses_the_pause_and_changes_nothing() {
    let h = Harness::new().await;
    *h.store.fail_saves.lock().unwrap() = true;
    let error = h.call("jobs.pause", json!({})).await.expect_err("the save failed");
    assert_eq!(error.code, RpcError::INTERNAL);
    assert!(!hello_says_paused(&h), "the pause took effect without being saved");
}

/// A job whose first turn runs, with a message for that turn held while the queue is paused.
async fn held_message(h: &mut Harness) -> (JobInfo, Agent) {
    h.report_quota(100.0, None);
    let (job, mut agent) = h.working(h.spec("first")).await;
    pause(h).await;
    h.call("job.send", json!({"job": job.id, "text": "held message"})).await.unwrap();
    assert!(agent.heard_within(SHORT).await.is_none(), "a message went into a paused session");
    (job, agent)
}

/// The session the job goes on with gets the held message once, and when its turn ends no turn
/// of the job's own follows: nothing was asked for.
async fn held_message_goes_in_once(h: &mut Harness, job: &JobInfo) {
    let mut next = h.agent().await;
    assert!(next.told().await.contains("held message"), "the held message did not go in");
    next.turn_end(Outcome::Done, None).await;
    tokio::time::sleep(SHORT).await;
    assert_eq!(h.get(&job.id).await.state, JobState::Idle, "a turn began that nobody asked for");
    assert!(next.heard_within(SHORT).await.is_none(), "a turn began that nobody asked for");
}

#[tokio::test]
async fn a_held_message_starts_no_extra_turn_after_a_turn_ended_by_the_limit() {
    let mut h = Harness::new().await;
    let (job, mut agent) = held_message(&mut h).await;
    agent.turn_end(Outcome::Limit, Some(h.now() + 60 * MINUTE)).await;
    h.until(&job.id, JobState::Held).await;
    agent.closed().await;
    resume(&h).await;
    h.pass(60).await;
    held_message_goes_in_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_held_message_starts_no_extra_turn_after_a_turn_that_failed() {
    let mut h = Harness::new().await;
    let (job, agent) = held_message(&mut h).await;
    agent.turn_end(Outcome::Failed, None).await;
    h.until(&job.id, JobState::Failed).await;
    resume(&h).await;
    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    held_message_goes_in_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_held_message_starts_no_extra_turn_after_the_agent_crashed() {
    let mut h = Harness::new().await;
    let (job, agent) = held_message(&mut h).await;
    agent.emit(EventBody::Exit { code: Some(1), reason: Some("crash".into()) }).await;
    h.until(&job.id, JobState::Queued).await;
    resume(&h).await;
    held_message_goes_in_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_held_message_starts_no_extra_turn_after_a_stop() {
    let mut h = Harness::new().await;
    let (job, mut agent) = held_message(&mut h).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    h.until(&job.id, JobState::Stopped).await;
    agent.closed().await;
    resume(&h).await;
    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    held_message_goes_in_once(&mut h, &job).await;
}

/// Calls one job tool as the job that owns `secret`, over the job's own endpoint.
async fn tool(socket: &Path, secret: &str, name: &str, args: Value) -> Result<Value, String> {
    let mut client = client::connect(socket).await.map_err(|error| error.to_string())?;
    client.hello().await?;
    let params = json!({"secret": secret, "tool": name, "args": args});
    let reply = client.call("jobtools.call", params).await?;
    let text = reply["text"].as_str().unwrap_or_default();
    Ok(serde_json::from_str(text).unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_child_note_waits_for_the_queue_while_paused_and_goes_in_once() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let endpoints = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(endpoints.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let mut spec = h.spec("parent task");
    spec["job_tools"] = json!(true);
    let root = h.job("job.start", spec).await;
    let mut parent = h.agent().await;
    parent.told().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    // The name the engine handed to the agent: on Windows it is a pipe with random digits.
    let socket = parent.spec.job_tools.clone().expect("the job has its job tools").endpoint;
    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let mut child = h.agent().await;
    child.told().await;
    h.until(&child_id, JobState::Working).await;

    // The child goes idle while the queue is paused: its note must not start a turn in the parent.
    pause(&h).await;
    child.turn_end(Outcome::Done, None).await;
    h.until(&child_id, JobState::Idle).await;
    assert!(parent.heard_within(SHORT).await.is_none(), "a child's note went into a paused parent");

    // The parent's turn ends and the note goes in with the queue, once, on resume.
    parent.turn_end(Outcome::Done, None).await;
    h.until(&root.id, JobState::Queued).await;
    resume(&h).await;
    assert!(parent.told().await.contains("data for you"), "the note did not reach the parent");
    h.until(&root.id, JobState::Working).await;
    parent.turn_end(Outcome::Done, None).await;
    h.until(&root.id, JobState::Idle).await;
    assert!(parent.heard_within(SHORT).await.is_none(), "the note went in twice");
}
