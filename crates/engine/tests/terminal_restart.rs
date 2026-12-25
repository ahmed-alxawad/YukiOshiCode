//! What a backend does with jobs whose agent may still run in a terminal after a restart.

mod support;

use std::sync::atomic::Ordering;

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
