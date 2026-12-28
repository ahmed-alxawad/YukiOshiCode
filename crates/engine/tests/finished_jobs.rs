//! A finished job that has left memory is read back from the store when a client asks for it.

mod support;

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

#[tokio::test]
async fn a_finished_job_is_read_back_from_the_store_after_it_leaves_memory() {
    let mut h = Harness::new().await;
    let spec = h.spec("start");
    let (job, agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.pass(6).await;
    h.until(&job.id, JobState::Done).await;
    // Quiet for longer than the time a finished job stays in memory.
    let mut h = h.restart().await;
    h.pass(20).await;

    assert_eq!(h.get(&job.id).await.state, JobState::Done);
    let all = h.call("job.list", json!({"all": true})).await.unwrap();
    assert_eq!(all.as_array().unwrap().len(), 1);

    // A new message goes on in the job's session, from the record that the store holds.
    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    let mut resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("native-1"));
    assert_eq!(resumed.told().await, "more");
}

#[tokio::test]
async fn the_job_list_comes_in_pages() {
    let h = Harness::new().await;
    let mut ids = Vec::new();
    for _ in 0..5 {
        let mut spec = h.spec("hi");
        spec["session"] = json!("fresh");
        ids.push(h.job("job.start", spec).await.id);
    }
    let all = h.call("job.list", json!({"all": true})).await.expect("list");
    let mut paged = Vec::new();
    let mut after = None;
    loop {
        let mut params = json!({"all": true, "limit": 2});
        if let Some(after) = &after {
            params["after"] = json!(after);
        }
        let page = h.call("job.list", params).await.expect("page");
        let page = page.as_array().expect("an array").clone();
        assert!(page.len() <= 2, "{} jobs in a page of 2", page.len());
        let Some(last) = page.last() else { break };
        after = Some(last["id"].clone());
        paged.extend(page);
    }
    let listed =
        |jobs: &[serde_json::Value]| jobs.iter().map(|job| job["id"].clone()).collect::<Vec<_>>();
    assert_eq!(listed(&paged), listed(all.as_array().expect("an array")));
    assert_eq!(paged.len(), ids.len());
}

#[tokio::test]
async fn newest_first_pages_with_a_state_filter_walk_every_matching_job() {
    let mut h = Harness::new().await;
    // One job works and three wait in a paused queue, so no state changes while the pages are read.
    let spec = h.spec("hi");
    let _working = h.working(spec).await;
    h.call("jobs.pause", json!({})).await.expect("pause");
    for _ in 0..3 {
        let mut spec = h.spec("hi");
        spec["session"] = json!("fresh");
        h.job("job.start", spec).await;
    }
    let all = h.call("job.list", json!({"all": true})).await.expect("list");
    let all = all.as_array().expect("an array").clone();
    let state = all[1]["state"].clone();
    let matching: Vec<_> = all.iter().filter(|job| job["state"] == state).cloned().collect();
    assert_eq!((all.len(), matching.len()), (4, 3), "the working job is left out");
    let mut newest_first = matching.clone();
    newest_first.reverse();

    let mut walked = Vec::new();
    let mut after = None;
    loop {
        let mut params = json!({"all": true, "limit": 1, "order": "newest", "state": state});
        if let Some(after) = &after {
            params["after"] = json!(after);
        }
        let page = h.call("job.list", params).await.expect("page");
        let Some(last) = page.as_array().expect("an array").last().cloned() else { break };
        after = Some(last["id"].clone());
        walked.push(last);
    }
    assert_eq!(walked, newest_first);

    let by_prefix =
        h.call("job.list", json!({"all": true, "prefix": all[1]["id"]})).await.expect("prefix");
    assert_eq!(by_prefix.as_array().expect("an array"), &vec![all[1].clone()]);

    for bad in [
        json!({"all": true, "order": "sideways"}),
        json!({"all": true, "state": []}),
        json!({"all": true, "state": "nowhere"}),
        json!({"all": true, "prefix": ""}),
    ] {
        let error = h.call("job.list", bad).await.expect_err("a bad value is refused");
        assert_eq!(error.code, RpcError::INVALID_PARAMS);
    }
}

/// Starts five jobs, marks them finished on disk, restarts the backend and lets them leave memory:
/// the pages then come from the store. Returns the harness and the list of all jobs, oldest first.
async fn five_stored_jobs() -> (Harness, Vec<serde_json::Value>) {
    let h = Harness::new().await;
    for _ in 0..5 {
        let mut spec = h.spec("hi");
        spec["session"] = json!("fresh");
        h.job("job.start", spec).await;
    }
    let all = h.call("job.list", json!({"all": true})).await.expect("list");
    let all = all.as_array().expect("an array").clone();
    // Finished on disk, so that after the restart they leave memory and the pages come from the store.
    for job in &all {
        h.set_stored_state(job["id"].as_str().expect("an id"), JobState::Done);
    }
    let h = h.restart().await;
    h.pass(20).await;
    (h, all)
}

fn ids(jobs: &[serde_json::Value]) -> Vec<serde_json::Value> {
    jobs.iter().map(|job| job["id"].clone()).collect()
}

#[tokio::test]
async fn a_page_cursor_with_its_created_time_survives_the_job_being_removed() {
    let (h, all) = five_stored_jobs().await;
    let first = h.call("job.list", json!({"all": true, "limit": 2})).await.expect("page");
    let last = first.as_array().expect("an array").last().expect("a job").clone();
    let removed = last["id"].as_str().expect("an id").to_owned();
    h.remove_stored(&removed);

    let mut walked = Vec::new();
    let (mut after, mut created) = (last["id"].clone(), last["created"].clone());
    loop {
        let params = json!({"all": true, "limit": 2, "after": after, "after_created": created});
        let page = h.call("job.list", params).await.expect("the next page");
        let page = page.as_array().expect("an array").clone();
        let Some(end) = page.last().cloned() else { break };
        after = end["id"].clone();
        created = end["created"].clone();
        walked.extend(page);
    }
    assert_eq!(ids(&walked), ids(&all[2..]), "no job twice, none left out");

    // Without the created time a job that is on record nowhere is refused, as before.
    let error = h
        .call("job.list", json!({"all": true, "after": "job-ffffff-1"}))
        .await
        .expect_err("an unknown job without its created time is refused");
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
}

#[tokio::test]
async fn a_newest_first_walk_with_a_state_filter_survives_its_cursor_being_removed() {
    let (h, _) = five_stored_jobs().await;
    let all = h.call("job.list", json!({"all": true})).await.expect("list");
    let all = all.as_array().expect("an array").clone();
    let state = all[0]["state"].clone();
    let mut expected: Vec<_> = all.iter().filter(|job| job["state"] == state).cloned().collect();
    expected.reverse();
    assert!(expected.len() >= 2, "the walk needs two matching jobs");

    let params = json!({"all": true, "limit": 1, "order": "newest", "state": state});
    let first = h.call("job.list", params).await.expect("first page");
    let cursor = first.as_array().expect("an array")[0].clone();
    h.remove_stored(cursor["id"].as_str().expect("an id"));

    let mut walked = Vec::new();
    let (mut after, mut created) = (cursor["id"].clone(), cursor["created"].clone());
    loop {
        let params = json!({
            "all": true, "limit": 1, "order": "newest", "state": state,
            "after": after, "after_created": created,
        });
        let page = h.call("job.list", params).await.expect("the next page");
        let Some(end) = page.as_array().expect("an array").last().cloned() else { break };
        after = end["id"].clone();
        created = end["created"].clone();
        walked.push(end);
    }
    assert_eq!(walked, expected[1..].to_vec());
}

#[tokio::test]
async fn a_cursor_that_left_the_state_filter_keeps_the_walk_in_place() {
    let (h, _) = five_stored_jobs().await;
    let all = h.call("job.list", json!({"all": true})).await.expect("list");
    let all = all.as_array().expect("an array").clone();
    let state = all[0]["state"].clone();
    let matching: Vec<_> = all.iter().filter(|job| job["state"] == state).cloned().collect();
    assert!(matching.len() >= 2, "the walk needs two matching jobs");
    let cursor = matching[0].clone();
    // The cursor's stored state is now another one, so the state filter no longer holds it.
    let other = if state == json!("failed") { JobState::Stopped } else { JobState::Failed };
    h.set_stored_state(cursor["id"].as_str().expect("an id"), other);

    let params = json!({
        "all": true, "limit": 10, "state": state,
        "after": cursor["id"], "after_created": cursor["created"],
    });
    let rest = h.call("job.list", params).await.expect("the rest of the walk");
    let rest = rest.as_array().expect("an array").clone();
    assert_eq!(ids(&rest), ids(&matching[1..]));
}
