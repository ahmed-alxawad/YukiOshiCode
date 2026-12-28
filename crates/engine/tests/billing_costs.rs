//! The billing of a job as the program reports it, and what the jobs cost per agent and model.
//! Fake agents only: the adapter is the test's own, so no program runs.

mod support;

use serde_json::{Value, json};
use support::*;
use yukioshi_agent_protocol::*;

/// The cost of the agent in the answer of `usage.watch`, if there is one.
async fn cost_of(h: &Harness, agent: &str) -> Option<Value> {
    let answer = h.call("usage.watch", json!({"on": false})).await.expect("usage.watch");
    answer["costs"].as_array().expect("costs").iter().find(|cost| cost["agent"] == agent).cloned()
}

/// Waits until the job's billing is the one given: the program's answer is handled in the table.
async fn billing_becomes(h: &Harness, job: &str, billing: Billing) {
    for _ in 0..200 {
        if h.get(job).await.billing == billing {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the billing did not become {billing:?}");
}

/// Waits until the job has used the given input tokens: the table handles the program's events in order.
async fn input_becomes(h: &Harness, job: &str, input: u64) {
    for _ in 0..200 {
        if h.get(job).await.tokens.input == input {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the tokens did not reach {input}");
}

/// Ends a job the way the user does: it is stopped, which is a final state.
async fn finish(h: &Harness, job: &str) {
    h.call("job.stop", json!({"job": job})).await.expect("job.stop");
}

#[tokio::test]
async fn billing_is_what_the_program_reports_and_unknown_until_then() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("first")).await;
    assert_eq!(h.get(&job.id).await.billing, Billing::Unknown, "nothing reported yet");
    agent.emit(EventBody::Billing { billing: Billing::Subscription }).await;
    billing_becomes(&h, &job.id, Billing::Subscription).await;
    let listed = h.call("job.list", json!({"all": true})).await.expect("list");
    assert_eq!(listed[0]["billing"], "subscription", "{listed}");
}

#[tokio::test]
async fn billing_is_kept_in_the_record_across_a_restart() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("first")).await;
    agent.emit(EventBody::Billing { billing: Billing::Api }).await;
    billing_becomes(&h, &job.id, Billing::Api).await;
    let h = h.restart().await;
    assert_eq!(h.get(&job.id).await.billing, Billing::Api);
}

#[tokio::test]
async fn an_old_record_without_billing_reads_as_unknown() {
    let h = Harness::new().await;
    let job = h.start("first").await;
    let mut info = serde_json::to_value(h.get(&job.id).await).expect("json");
    info.as_object_mut().expect("object").remove("billing");
    let old: JobInfo = serde_json::from_value(info).expect("an old record still reads");
    assert_eq!(old.billing, Billing::Unknown);
}

#[tokio::test]
async fn a_finished_job_adds_its_tokens_to_the_cost_of_its_agent_and_model() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("first")).await;
    agent.emit(EventBody::Started { native_session_id: None, model: Some("m1".into()) }).await;
    agent.emit(EventBody::Tokens(Tokens { input: 100, output: 50, ..Default::default() })).await;
    input_becomes(&h, &job.id, 100).await;
    assert_eq!(h.get(&job.id).await.model.as_deref(), Some("m1"));
    finish(&h, &job.id).await;
    h.until(&job.id, JobState::Stopped).await;
    let cost = cost_of(&h, "claude").await.expect("a cost after the job");
    assert_eq!(cost["jobs"], 1, "{cost}");
    assert_eq!(cost["tokens_avg"], 150, "{cost}");
    assert_eq!(cost["model"], "m1", "{cost}");
    assert!(cost["percent_avg"].is_null() && cost["window"].is_null(), "{cost}");
}

#[tokio::test]
async fn job_costs_are_averaged_and_kept_across_a_restart() {
    let mut h = Harness::new().await;
    for tokens in [100u64, 300] {
        let (job, agent) = h.working(h.spec("again")).await;
        agent.emit(EventBody::Tokens(Tokens { input: tokens, ..Default::default() })).await;
        input_becomes(&h, &job.id, tokens).await;
        finish(&h, &job.id).await;
        h.until(&job.id, JobState::Stopped).await;
    }
    let cost = cost_of(&h, "claude").await.expect("a cost");
    assert_eq!(cost["jobs"], 2, "{cost}");
    assert_eq!(cost["tokens_avg"], 200, "{cost}");
    let h = h.restart().await;
    let cost = cost_of(&h, "claude").await.expect("the cost is kept");
    assert_eq!(cost["jobs"], 2, "{cost}");
    assert_eq!(cost["tokens_avg"], 200, "{cost}");
}

/// Opens and closes a usage window at once: its first answer reads the usage as the window sees it.
async fn read_before(h: &Harness) {
    h.call("usage.watch", json!({"on": true})).await.expect("usage.watch");
}

/// Waits until the cost of the agent has a measured percent, or until the wait is over.
async fn percent_of(h: &Harness, agent: &str) -> Option<Value> {
    for _ in 0..300 {
        if let Some(cost) = cost_of(h, agent).await
            && !cost["percent_avg"].is_null()
        {
            return Some(cost);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    None
}

/// Lets the poller take the reading after the jobs: the backend's own tick starts it.
async fn reading_after(h: &Harness) {
    let before = h.adapter.usage_calls.load(std::sync::atomic::Ordering::SeqCst);
    for _ in 0..200 {
        soon(h.engine.tick()).await;
        if h.adapter.usage_calls.load(std::sync::atomic::Ordering::SeqCst) > before {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no reading came after the job");
}

#[tokio::test]
async fn a_job_alone_between_two_readings_has_its_percent_measured() {
    let mut h = Harness::new().await;
    h.report_quota(80.0, None);
    read_before(&h).await;
    let (job, _agent) = h.working(h.spec("alone")).await;
    h.report_quota(75.0, None);
    finish(&h, &job.id).await;
    h.until(&job.id, JobState::Stopped).await;
    reading_after(&h).await;
    let cost = percent_of(&h, "claude").await.expect("a measured percent");
    assert!((cost["percent_avg"].as_f64().unwrap() - 5.0).abs() < 1e-6, "{cost}");
    assert_eq!(cost["window"], "5 hours", "{cost}");
}

#[tokio::test]
async fn the_percent_is_averaged_over_the_measured_jobs() {
    let mut h = Harness::new().await;
    h.report_quota(80.0, None);
    read_before(&h).await;
    for left in [75.0, 60.0] {
        let (job, _agent) = h.working(h.spec("again")).await;
        h.report_quota(left, None);
        finish(&h, &job.id).await;
        h.until(&job.id, JobState::Stopped).await;
        reading_after(&h).await;
        // The next job starts after this reading, so its before is this reading.
        h.report_quota(left, None);
    }
    let cost = percent_of(&h, "claude").await.expect("a measured percent");
    assert!((cost["percent_avg"].as_f64().unwrap() - 10.0).abs() < 1e-6, "{cost}");
}

#[tokio::test]
async fn two_jobs_at_once_leave_the_percent_unknown() {
    let mut h = Harness::new().await;
    h.report_quota(80.0, None);
    read_before(&h).await;
    let (first, _a) = h.working(h.spec("first")).await;
    // Another folder, so that the second job is not held back by the first one's folder.
    let other = tempfile::tempdir().expect("a folder");
    let spec = json!({"prompt": "second", "cwd": other.path(), "agent": "claude"});
    let (second, _b) = h.working(spec).await;
    h.report_quota(70.0, None);
    finish(&h, &first.id).await;
    finish(&h, &second.id).await;
    h.until(&second.id, JobState::Stopped).await;
    reading_after(&h).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let cost = cost_of(&h, "claude").await.expect("a cost");
    assert!(cost["percent_avg"].is_null() && cost["window"].is_null(), "{cost}");
}

#[tokio::test]
async fn no_reading_before_the_job_leaves_the_percent_unknown() {
    let mut h = Harness::new().await;
    let (job, _agent) = h.working(h.spec("unread")).await;
    h.report_quota(70.0, None);
    finish(&h, &job.id).await;
    h.until(&job.id, JobState::Stopped).await;
    reading_after(&h).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let cost = cost_of(&h, "claude").await.expect("a cost");
    assert!(cost["percent_avg"].is_null() && cost["window"].is_null(), "{cost}");
}

#[tokio::test]
async fn a_window_that_reset_during_the_job_leaves_the_percent_unknown() {
    let mut h = Harness::new().await;
    h.report_quota(80.0, Some(h.now() + 60 * MINUTE));
    read_before(&h).await;
    let (job, _agent) = h.working(h.spec("reset")).await;
    h.report_quota(20.0, Some(h.now() + 5 * 60 * MINUTE));
    finish(&h, &job.id).await;
    h.until(&job.id, JobState::Stopped).await;
    reading_after(&h).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let cost = cost_of(&h, "claude").await.expect("a cost");
    assert!(cost["percent_avg"].is_null() && cost["window"].is_null(), "{cost}");
}

/// Waits until the measured percent of the agent is the one given, or until the wait is over.
async fn percent_becomes(h: &Harness, agent: &str, want: f64) -> Option<Value> {
    for _ in 0..300 {
        if let Some(cost) = cost_of(h, agent).await
            && cost["percent_avg"].as_f64().is_some_and(|avg| (avg - want).abs() < 1e-6)
        {
            return Some(cost);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    None
}

#[tokio::test]
async fn the_percent_average_keeps_its_job_count_across_a_restart() {
    let mut h = Harness::new().await;
    let mut left = 80.0;
    h.report_quota(left, None);
    read_before(&h).await;
    for _ in 0..3 {
        let (job, _agent) = h.working(h.spec("again")).await;
        left -= 5.0;
        h.report_quota(left, None);
        finish(&h, &job.id).await;
        h.until(&job.id, JobState::Stopped).await;
        reading_after(&h).await;
    }
    let mut h = h.restart().await;
    h.report_quota(left, None);
    read_before(&h).await;
    let (job, _agent) = h.working(h.spec("again")).await;
    left -= 2.0;
    h.report_quota(left, None);
    finish(&h, &job.id).await;
    h.until(&job.id, JobState::Stopped).await;
    reading_after(&h).await;
    // Four measured jobs: (5 + 5 + 5 + 2) / 4. A restart that forgets the count gives 3.5.
    let cost = percent_becomes(&h, "claude", 4.25).await.expect("the average of four jobs");
    assert_eq!(cost["jobs"], 4, "{cost}");
}
