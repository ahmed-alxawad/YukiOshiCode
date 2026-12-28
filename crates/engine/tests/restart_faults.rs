//! A backend that dies without a clean shutdown, with jobs queued, held and running, a paused
//! queue, and a turn that has its message. The next backend on the same data must lose no job and
//! no message, must not send a text to an agent twice, must keep the pause, and must continue a
//! cut-off turn with the continue note rather than with the user's text.

mod support;

use std::{sync::atomic::Ordering, time::Duration};

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

const SHORT: Duration = Duration::from_millis(300);

fn hello_says_paused(h: &Harness) -> bool {
    let facts = Handler::hello_extras(&*h.engine);
    facts["queue_paused"] == serde_json::Value::Bool(true)
}

#[tokio::test]
async fn a_queued_job_behind_a_paused_queue_survives_a_crash_and_starts_once() {
    let h = Harness::new().await;
    h.report_quota(100.0, None);
    h.call("jobs.pause", json!({})).await.expect("the user may pause the queue");

    let job = h.start("waits behind the pause").await;
    assert_eq!(job.state, JobState::Queued);

    let mut h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Queued, "the job was lost or started");
    assert!(hello_says_paused(&h), "the pause was lost over the crash");
    assert!(h.no_session_within(SHORT).await, "a paused queue opened a session after the crash");

    h.call("jobs.resume_queue", json!({})).await.expect("the user may resume");
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("waits behind the pause"));
    assert!(agent.heard_within(SHORT).await.is_none(), "the message reached the agent twice");
}

#[tokio::test]
async fn a_held_job_keeps_its_text_over_a_crash_and_sends_it_once() {
    let h = Harness::new().await;
    h.report_quota(0.0, Some(h.now() + 120 * MINUTE));
    let job = h.start("held by the quota").await;
    h.until(&job.id, JobState::Held).await;

    let mut h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Held, "the hold was lost over the crash");
    h.report_quota(100.0, None);
    h.pass(121).await;
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("held by the quota"));
    assert!(agent.heard_within(SHORT).await.is_none(), "the message reached the agent twice");
}

#[tokio::test]
async fn a_running_turn_that_has_its_message_is_continued_with_the_note_after_a_crash() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let (job, mut agent) = h.working(h.spec("first task")).await;
    h.call("job.send", json!({"job": job.id, "text": "second message"})).await.unwrap();
    assert_eq!(agent.told().await, "second message");
    // The turn is still running, so the engine is busy: the confirmation is given a moment to land.
    tokio::time::sleep(SHORT).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert_eq!(h.get(&job.id).await.state, JobState::Queued);
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains("cut off"), "a cut-off turn got {told:?}, not the continue note");
    assert!(!told.contains("first task") && !told.contains("second message"), "a text was resent");
    assert!(agent.heard_within(SHORT).await.is_none(), "a text was sent twice");
}

#[tokio::test]
async fn a_turn_cut_by_the_quota_keeps_the_continue_note_over_a_crash_while_held() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let (job, agent) = h.working(h.spec("first task")).await;
    let reset = h.now() + 120 * MINUTE;
    h.report_quota(0.0, Some(reset));
    h.limit_without_reset(&agent).await;
    h.until(&job.id, JobState::Held).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    h.pass(121).await;
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(
        told.contains("cut off"),
        "a turn cut by the quota lost its continue note over a crash, got {told:?}"
    );
    assert!(!told.contains("first task"), "the user's text was resent");
}

/// The note that goes before a text the last backend may already have given to the agent.
const REPEAT: &str = "connection broke";

#[tokio::test]
async fn a_message_whose_mark_cannot_be_stored_is_not_sent() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let (job, mut agent) = h.working(h.spec("first task")).await;
    *h.store.fail_saves.lock().unwrap() = true;
    let refused = h.call("job.send", json!({"job": job.id, "text": "second message"})).await;
    *h.store.fail_saves.lock().unwrap() = false;
    assert!(refused.is_err(), "a message was accepted without its mark stored");
    assert!(agent.heard_within(SHORT).await.is_none(), "a message went out without its mark");

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains("cut off"), "got {told:?}");
    assert!(!told.contains("second message"), "the refused message came back after the crash");
}

#[tokio::test]
async fn a_text_taken_without_a_native_session_id_is_sent_again_as_it_was() {
    let mut h = Harness::new().await;
    h.adapter.no_native_id.store(true, Ordering::SeqCst);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    h.report_quota(100.0, None);
    let job = h.start("first task").await;
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("first task"));
    tokio::time::sleep(SHORT).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert_eq!(h.get(&job.id).await.state, JobState::Queued);
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains("first task") && !told.contains(REPEAT), "got {told:?}");
    assert!(agent.heard_within(SHORT).await.is_none(), "the text was sent twice");
}

#[tokio::test]
async fn a_text_taken_before_its_confirmation_is_sent_once_more_with_a_note() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    h.start("first task").await;
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("first task"));
    // The session id is stored when the agent reports it, before the text is sent.
    tokio::time::sleep(SHORT).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains(REPEAT) && told.contains("first task"), "got {told:?}");
    assert!(agent.heard_within(SHORT).await.is_none(), "the text was sent twice");
}

#[tokio::test]
async fn a_confirmed_text_is_not_sent_again_after_a_crash() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let (job, _agent) = h.working(h.spec("first task")).await;
    // The confirmation is given a moment to land.
    tokio::time::sleep(SHORT).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert_eq!(h.get(&job.id).await.state, JobState::Queued);
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains("cut off"), "got {told:?}");
    assert!(!told.contains("first task") && !told.contains(REPEAT), "a text was resent");
}

#[tokio::test]
async fn a_second_crash_at_the_same_text_holds_the_job_for_the_user() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    let job = h.start("first task").await;
    let mut agent = h.agent().await;
    agent.told().await;
    tokio::time::sleep(SHORT).await;

    // The first repeat goes out, and is not confirmed either.
    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains(REPEAT));
    tokio::time::sleep(SHORT).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert!(h.no_session_within(SHORT).await, "the text was sent a second time after a crash");
    assert_eq!(h.get(&job.id).await.state, JobState::Idle, "the job was not held for the user");

    h.call("job.resume", json!({"job": job.id})).await.expect("the user may resume");
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains("first task"), "the user's resume did not send it, got {told:?}");
}

#[tokio::test]
async fn a_stopped_job_with_an_open_mark_sends_nothing_after_a_crash() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    let job = h.start("first task").await;
    let mut agent = h.agent().await;
    agent.told().await;
    tokio::time::sleep(SHORT).await;
    h.call("job.stop", json!({"job": job.id})).await.expect("the user may stop the job");
    h.until(&job.id, JobState::Stopped).await;

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert!(h.no_session_within(SHORT).await, "a stopped job opened a session");
    assert_eq!(h.get(&job.id).await.state, JobState::Stopped);
}

#[tokio::test]
async fn a_repeat_waits_while_the_queue_is_paused_and_goes_on_at_resume() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    h.start("first task").await;
    let mut agent = h.agent().await;
    agent.told().await;
    tokio::time::sleep(SHORT).await;
    h.call("jobs.pause", json!({})).await.expect("the user may pause the queue");

    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert!(hello_says_paused(&h), "the pause was lost over the crash");
    assert!(h.no_session_within(SHORT).await, "a paused queue sent the repeat");

    h.call("jobs.resume_queue", json!({})).await.expect("the user may resume");
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains(REPEAT) && told.contains("first task"), "got {told:?}");
    assert!(agent.heard_within(SHORT).await.is_none(), "the text was sent twice");
}

#[tokio::test]
async fn a_message_sent_during_a_repeat_keeps_the_crash_count_of_the_text() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    let job = h.start("first task").await;
    let mut agent = h.agent().await;
    agent.told().await;
    tokio::time::sleep(SHORT).await;

    // The first repeat goes out with the note, and is not confirmed either.
    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    h.adapter.hold_confirm.store(true, Ordering::SeqCst);
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains(REPEAT));
    // A message that the user sends into the same session replaces the open mark.
    // The fake agent never returns from a send that is held, so the message is only accepted here.
    h.call("job.send", json!({"job": job.id, "text": "second message"})).await.unwrap();
    tokio::time::sleep(SHORT).await;

    // A second crash at the same open text holds the job; it must not send the text a third time.
    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    assert!(h.no_session_within(SHORT).await, "the first text was sent a third time");
    assert_eq!(h.get(&job.id).await.state, JobState::Idle, "the job was not held for the user");
}
