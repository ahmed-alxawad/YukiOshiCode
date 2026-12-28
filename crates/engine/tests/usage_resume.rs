//! A job stopped by a usage limit goes on exactly once after the reset: when the reset passes, across
//! a backend restart before or after the reset, and across clock jumps. A new job for an agent with
//! no quota left waits, and a reset time that is not known is never guessed.

mod support;

use std::time::Duration;

use support::*;
use yukioshi_agent_protocol::*;

const SHORT: Duration = Duration::from_millis(300);
const HOUR: Millis = 60 * MINUTE;
const DAY: Millis = 24 * HOUR;

/// A job whose turn was cut off by a used-up quota that resets in an hour. Returns the harness, the
/// job's id and the reset time; the first agent has been given the text already.
async fn held() -> (Harness, JobId, Millis) {
    let mut h = Harness::new().await;
    // Days ahead, so that a clock set back by days stays after the start of the clock.
    h.set_clock(h.now() + 5 * DAY);
    h.report_quota(100.0, None);
    let (job, agent) = h.working(h.spec("held job text")).await;
    let reset = h.now() + HOUR;
    h.report_quota(0.0, Some(reset));
    h.limit_without_reset(&agent).await;
    h.until(&job.id, JobState::Held).await;
    assert_eq!(h.get(&job.id).await.held_until, Some(reset));
    (h, job.id, reset)
}

/// The job goes on once: a session opens with the continue note, and no text follows it.
async fn goes_on_once(h: &mut Harness, job: &str) {
    let mut agent = h.agent().await;
    let told = agent.told().await;
    assert!(told.contains("cut off"), "the cut-off turn got {told:?}, not the continue note");
    assert!(!told.contains("held job text"), "the user's text was resent: {told:?}");
    assert!(agent.heard_within(SHORT).await.is_none(), "the job was sent more than once");
    h.until(job, JobState::Working).await;
    h.call("job.get", serde_json::json!({"job": job})).await.expect("the job exists");
    assert!(h.no_session_within(SHORT).await, "a second session was opened for the job");
}

#[tokio::test]
async fn a_held_job_goes_on_once_when_the_reset_passes() {
    let (mut h, job, reset) = held().await;
    h.report_quota(0.0, Some(reset));
    h.pass(59).await;
    assert_eq!(h.get(&job).await.state, JobState::Held, "went on before the reset");
    h.report_quota(100.0, None);
    h.pass(2).await;
    goes_on_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_restart_before_the_reset_keeps_the_hold_and_goes_on_once() {
    let (h, job, reset) = held().await;
    let mut h = h.crash().await;
    h.report_quota(0.0, Some(reset));
    assert_eq!(h.get(&job).await.state, JobState::Held, "the hold was lost over the restart");
    h.pass(30).await;
    assert_eq!(h.get(&job).await.state, JobState::Held, "went on before the reset");
    h.report_quota(100.0, None);
    h.pass(31).await;
    goes_on_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_restart_after_the_reset_goes_on_once() {
    let (h, job, reset) = held().await;
    h.report_quota(100.0, None);
    // The reset passes while the backend is down.
    h.set_clock(reset + 5 * MINUTE);
    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    h.pass_seconds(1).await;
    goes_on_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_forward_clock_jump_during_a_restart_goes_on_once() {
    let (h, job, _reset) = held().await;
    let mut h = h.crash().await;
    h.set_clock(h.now() + 3 * DAY);
    h.report_quota(100.0, None);
    h.pass_seconds(1).await;
    goes_on_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_backward_clock_jump_during_a_restart_keeps_the_time_left() {
    let (h, job, _reset) = held().await;
    // An hour is left of the hold. The clock is set back two days while the backend is down.
    h.set_clock(h.now() - 2 * DAY);
    let mut h = h.crash().await;
    h.report_quota(100.0, None);
    h.pass(59).await;
    assert_eq!(h.get(&job).await.state, JobState::Held, "went on before its hour was over");
    h.pass(2).await;
    goes_on_once(&mut h, &job).await;
}

#[tokio::test]
async fn a_new_job_for_an_agent_with_no_quota_left_waits_for_the_reset() {
    let mut h = Harness::new().await;
    let reset = h.now() + HOUR;
    h.report_quota(0.0, Some(reset));
    let job = h.start("the task").await;
    h.until(&job.id, JobState::Held).await;
    assert!(h.no_session_within(SHORT).await, "a job started on an empty quota");
    assert_eq!(h.get(&job.id).await.held_until, Some(reset));
    h.pass(59).await;
    assert!(h.no_session_within(SHORT).await, "a job started before the reset");
    h.pass(2).await;
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("the task"));
    assert!(agent.heard_within(SHORT).await.is_none(), "the job was sent twice");
}

#[tokio::test]
async fn an_empty_quota_with_no_reset_time_is_not_guessed_past() {
    let mut h = Harness::new().await;
    h.report_quota(0.0, None);
    let job = h.start("the task").await;
    h.until(&job.id, JobState::Held).await;
    // Each blind wait ends with a new look at the quota, which is still empty: nothing starts.
    h.pass(15).await;
    assert!(h.no_session_within(SHORT).await, "a job started on an empty quota with no reset");
    h.pass(15).await;
    assert!(h.no_session_within(SHORT).await, "a job started on an empty quota with no reset");
    h.report_quota(100.0, None);
    h.pass(15).await;
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("the task"));
    assert!(agent.heard_within(SHORT).await.is_none(), "the job was sent twice");
}

#[tokio::test]
async fn a_new_job_waiting_on_an_empty_agent_goes_on_once_after_a_restart_and_the_reset() {
    let h = Harness::new().await;
    let reset = h.now() + HOUR;
    h.report_quota(0.0, Some(reset));
    let job = h.start("the task").await;
    h.until(&job.id, JobState::Held).await;
    let mut h = h.crash().await;
    h.report_quota(0.0, Some(reset));
    assert_eq!(h.get(&job.id).await.state, JobState::Held, "the wait was lost over the restart");
    h.pass(59).await;
    assert!(h.no_session_within(SHORT).await, "a job started before the reset");
    h.report_quota(100.0, None);
    h.pass(2).await;
    let mut agent = h.agent().await;
    assert!(agent.told().await.contains("the task"));
    assert!(agent.heard_within(SHORT).await.is_none(), "the job was sent twice");
    h.until(&job.id, JobState::Working).await;
}

#[tokio::test]
async fn a_queued_job_keeps_the_users_reserve() {
    let h = Harness::new().await;
    h.report_quota(30.0, Some(h.now() + HOUR));
    let mut spec = h.spec("reserved");
    spec["reserve_percent"] = serde_json::json!(50);
    let job = h.job("job.start", spec).await;
    h.until(&job.id, JobState::Held).await;
}
