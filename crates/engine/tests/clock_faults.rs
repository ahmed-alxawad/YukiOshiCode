//! Clock jumps, forward and backward, seen by the engine: the order of jobs and events must hold.

mod support;

use std::time::Duration;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

const HOUR: Millis = 60 * 60 * 1000;
const DAY: Millis = 24 * HOUR;

#[tokio::test]
async fn job_list_stays_sorted_by_created_after_a_backward_jump() {
    let h = Harness::new().await;
    h.set_clock(h.now() + 5 * DAY);
    let first = h.start("first").await;
    h.set_clock(h.now() - 2 * DAY);
    // A session of its own: otherwise the text may go on in the first job, when that one has its
    // agent session already.
    let mut spec = h.spec("second");
    spec["session"] = json!("fresh");
    let second = h.job("job.start", spec).await;

    let list = h.call("job.list", json!({"all": true})).await.expect("list");
    let created: Vec<Millis> = list
        .as_array()
        .expect("array")
        .iter()
        .map(|job| job["created"].as_u64().unwrap())
        .collect();
    let mut sorted = created.clone();
    sorted.sort_unstable();
    assert_eq!(created, sorted, "the list is in created order after the jump");
    assert_ne!(first.id, second.id);
}

#[tokio::test]
async fn events_keep_their_seq_order_across_a_backward_jump() {
    let mut h = Harness::new().await;
    h.set_clock(h.now() + 5 * DAY);
    let spec = h.spec("talk");
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.set_clock(h.now() - 3 * DAY);
    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    assert_eq!(agent.told().await, "more");
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let seqs: Vec<u64> =
        h.stored(&job.id).iter().map(|event| event["seq"].as_u64().unwrap()).collect();
    assert!(!seqs.is_empty());
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "seq rises by one at a time: {seqs:?}");
}

#[tokio::test]
async fn a_backward_jump_does_not_hold_a_held_job_for_days_longer_than_its_reset() {
    let h = Harness::new().await;
    h.set_clock(h.now() + 5 * DAY);
    let reset = h.now() + HOUR;
    h.report_quota(10.0, Some(reset));
    let job = h.start("look up a file").await.id;
    h.pass(1).await;
    h.until(&job, JobState::Held).await;

    // The reset was one hour away. The clock jumps back two days: the reset must still come one
    // hour after the moment of the report, not two days later.
    h.set_clock(h.now() - 2 * DAY);
    h.pass(90).await;
    h.until(&job, JobState::Working).await;
}

#[tokio::test]
async fn a_forward_jump_of_days_releases_a_held_job_once_and_kills_nothing() {
    let mut h = Harness::new().await;
    let reset = h.now() + HOUR;
    h.report_quota(10.0, Some(reset));
    let mut spec = h.spec("look up a file");
    spec["limits"] = json!({"minutes": 10});
    let job = h.job("job.start", spec).await.id;
    h.pass(1).await;
    h.until(&job, JobState::Held).await;

    // Three days pass at once: the reset has come, so the job goes out once, and that is all.
    h.set_clock(h.now() + 3 * DAY);
    h.pass_seconds(1).await;
    h.until(&job, JobState::Working).await;
    let mut agent = h.agent().await;
    assert_eq!(agent.told().await, "look up a file");
    assert!(agent.heard_within(Duration::from_millis(200)).await.is_none(), "sent more than once");

    // Another jump of days while the turn runs: the job is not restarted for silence, and the
    // ten minutes of its limit are not used up by the days that were jumped over.
    h.set_clock(h.now() + 5 * DAY);
    h.pass_seconds(1).await;
    assert_eq!(h.get(&job).await.state, JobState::Working, "the jump stopped the job");
    let heard = agent.heard_within(Duration::from_millis(200)).await;
    assert!(heard.is_none(), "restarted by the jump: {heard:?}");
}

#[tokio::test]
async fn a_forward_jump_of_forty_days_does_not_delete_a_job_finished_a_minute_ago() {
    let mut h = Harness::new().await;
    let spec = h.spec("start");
    let (job, agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.pass(6).await;
    h.until(&job.id, JobState::Done).await;

    // Real time has moved on by a few minutes; the clock says forty days more.
    h.set_clock(h.now() + 40 * DAY);
    h.pass_seconds(1).await;
    let found = h.call("job.get", json!({"job": job.id})).await;
    assert!(found.is_ok(), "the sweep deleted a job that finished minutes ago: {found:?}");
}

#[tokio::test]
async fn sweeps_run_again_soon_after_the_clock_is_set_back_by_days() {
    let h = Harness::new().await;
    h.set_clock(h.now() + 5 * DAY);
    // The jump forward holds the sweeps back for a day of running time.
    h.pass(26 * 60).await;
    let before = *h.store.sweeps.lock().unwrap();
    h.set_clock(h.now() - 3 * DAY);
    h.pass_seconds(1).await;
    assert!(
        *h.store.sweeps.lock().unwrap() > before,
        "no sweep after a backward jump: the last one is in the future"
    );
}

/// A job that has finished, in a backend that has run for a few minutes.
async fn finished_job() -> (Harness, JobId) {
    let mut h = Harness::new().await;
    let spec = h.spec("start");
    let (job, agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.pass(6).await;
    h.until(&job.id, JobState::Done).await;
    (h, job.id)
}

#[tokio::test]
async fn after_forty_days_off_old_jobs_stay_for_a_day_and_then_go() {
    let (h, job) = finished_job().await;
    h.set_clock(h.now() + 40 * DAY);
    let h = h.restart().await;
    h.pass_seconds(1).await;
    h.pass(23 * 60).await;
    assert!(h.call("job.get", json!({"job": job})).await.is_ok(), "deleted within the day");
    // Another restart does not forget how long is left.
    let h = h.restart().await;
    h.pass_seconds(1).await;
    assert!(h.call("job.get", json!({"job": job})).await.is_ok(), "deleted after a restart");
    h.pass(2 * 60).await;
    assert!(h.call("job.get", json!({"job": job})).await.is_err(), "kept after the day");
}

#[tokio::test]
async fn a_finished_job_leaves_memory_after_the_clock_is_set_back() {
    let (h, job) = finished_job().await;
    h.set_clock(h.now() - 10 * 60 * 1000);
    h.pass_seconds(1).await;
    // A job that has left memory is read from the store again, so it shows what only the store has.
    h.rename_stored(&job, "read from the store");
    assert_eq!(h.get(&job).await.title.as_deref(), Some("read from the store"));
}

/// A job whose record the store refused to save is still running in memory. The store's sweep
/// judges from the record it holds (finished, and old), so it must not delete the job's record.
#[tokio::test]
async fn a_running_job_whose_save_was_refused_is_not_swept_from_the_store() {
    let (h, job) = finished_job().await;
    *h.store.fail_saves.lock().unwrap() = true;
    h.call("job.send", json!({"job": job, "text": "more"})).await.expect("send");
    let listed = h.call("job.list", json!({"all": true})).await.expect("list");
    let state = listed[0]["state"].clone();
    assert_ne!(state, json!("done"), "the job goes on in memory");

    // A steady clock after a long sleep: nothing reads as a jump, so the sweep may delete.
    h.sleep(40 * 24 * 60).await;
    let stored = h.store.load().expect("load").0;
    assert!(
        stored.iter().any(|record| record.info.id == job),
        "the sweep deleted the record of a job that still runs"
    );
}
