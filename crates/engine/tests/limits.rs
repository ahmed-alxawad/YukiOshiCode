//! A turn that ends at a limit without saying when it is over.

mod support;

use support::*;
use yukioshi_agent_protocol::*;

#[tokio::test]
async fn a_used_up_window_holds_the_job_until_it_resets() {
    let mut h = Harness::new().await;
    let spec = h.spec("task");
    let (job, agent) = h.working(spec).await;
    let reset = h.now() + 120 * MINUTE;
    h.report_quota(0.0, Some(reset));
    h.limit_without_reset(&agent).await;
    h.until(&job.id, JobState::Held).await;
    assert!(h.get(&job.id).await.held_until.is_some());
    soon(async {
        while h.get(&job.id).await.held_until != Some(reset) {
            tokio::task::yield_now().await;
        }
    })
    .await;
    h.pass(120).await;
    assert!(h.agent().await.told().await.contains("Continue"));
}

#[tokio::test]
async fn quota_left_means_the_turn_failed_with_its_own_words() {
    let mut h = Harness::new().await;
    let spec = h.spec("task");
    let (job, agent) = h.working(spec).await;
    h.report_quota(40.0, None);
    h.limit_without_reset(&agent).await;
    h.until(&job.id, JobState::Failed).await;
    assert_eq!(h.get(&job.id).await.error.as_deref(), Some("disk quota exceeded"));
}

#[tokio::test]
async fn unknown_usage_is_tried_three_times_and_then_given_up() {
    let mut h = Harness::new().await;
    let spec = h.spec("task");
    let (job, mut agent) = h.working(spec).await;
    for _ in 0..3 {
        h.limit_without_reset(&agent).await;
        h.until(&job.id, JobState::Held).await;
        assert_eq!(h.get(&job.id).await.held_until, Some(h.now() + 15 * MINUTE));
        h.pass(14).await;
        assert_eq!(h.get(&job.id).await.state, JobState::Held);
        h.pass(1).await;
        agent = h.agent().await;
        agent.told().await;
        h.until(&job.id, JobState::Working).await;
    }
    h.limit_without_reset(&agent).await;
    h.until(&job.id, JobState::Failed).await;
    assert_eq!(h.get(&job.id).await.error.as_deref(), Some("disk quota exceeded"));
}
