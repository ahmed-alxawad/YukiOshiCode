//! The quota budget: jobs wait for the reserve, a job at the reserve is held until the reset, and
//! the user hears about each low level once.

mod support;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

const HOUR: Millis = 60 * 60 * 1000;

/// Lets time pass, a minute at a time, and the reads that it starts finish. The fake agent says
/// nothing, so the job must not be silent for the ten minutes that stop it.
async fn settle(h: &Harness, minutes: u64) {
    h.pass(minutes).await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
}

/// Counts the notices that tell the user the quota is low.
fn low_quota_notices(h: &Harness, job: &str) -> usize {
    h.stored(job)
        .iter()
        .filter(|event| event["text"].as_str().is_some_and(|text| text.contains("at or below")))
        .count()
}

#[tokio::test]
async fn jobs_wait_in_the_queue_when_the_running_ones_would_use_the_reserve() {
    let h = Harness::new().await;
    // 40% left and a 10% reserve: six jobs of 5% each fit, the seventh would reach the reserve.
    h.report_quota(40.0, Some(h.now() + HOUR));
    let mut jobs = Vec::new();
    for _ in 0..7 {
        let mut spec = h.spec("look up a file");
        spec["session"] = json!("fresh");
        jobs.push(h.job("job.start", spec).await.id);
    }
    h.pass(2).await;
    h.until(&jobs[5], JobState::Working).await;
    let seventh = h.get(&jobs[6]).await;
    assert_eq!(seventh.state, JobState::Queued, "the seventh job waits");
    assert!(seventh.error.as_deref().is_some_and(|e| e.contains("reserve")), "{seventh:?}");
}

#[tokio::test]
async fn a_job_at_the_reserve_is_held_until_the_reset_and_then_goes_on() {
    let h = Harness::new().await;
    let reset = h.now() + HOUR;
    h.report_quota(10.0, Some(reset));
    let job = h.start("look up a file").await.id;
    h.pass(1).await;
    h.until(&job, JobState::Held).await;
    let held = h.get(&job).await;
    assert_eq!(held.held_until, Some(reset), "held until the quota resets");
    assert!(held.error.as_deref().is_some_and(|e| e.contains("reserve")), "{held:?}");

    h.report_quota(80.0, Some(h.now() + 5 * HOUR));
    h.pass(61).await;
    h.until(&job, JobState::Working).await;
}

#[tokio::test]
async fn each_low_level_is_announced_once_with_the_reset_time() {
    let h = Harness::new().await;
    h.report_quota(30.0, Some(h.now() + HOUR));
    let job = h.start("look up a file").await.id;
    h.until(&job, JobState::Working).await;

    h.report_quota(24.0, Some(h.now() + HOUR));
    settle(&h, 5).await;
    assert_eq!(low_quota_notices(&h, &job), 1, "25 percent is announced");

    h.report_quota(22.0, Some(h.now() + HOUR));
    settle(&h, 1).await;
    assert_eq!(low_quota_notices(&h, &job), 1, "no second notice at the same level");

    h.report_quota(9.0, Some(h.now() + HOUR));
    settle(&h, 1).await;
    assert_eq!(low_quota_notices(&h, &job), 2, "10 percent is announced");

    h.report_quota(4.0, Some(h.now() + HOUR));
    settle(&h, 1).await;
    assert_eq!(low_quota_notices(&h, &job), 3, "5 percent is announced");
    let text = serde_json::to_string(&h.stored(&job)).unwrap();
    assert!(text.contains("resets in"), "the notice says when the quota resets");
}
