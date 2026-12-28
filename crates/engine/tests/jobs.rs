//! Starting, answering and ending jobs.

mod support;

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use support::*;
use yukioshi_agent_protocol::Network;
use yukioshi_agent_protocol::*;

#[tokio::test]
async fn a_job_runs_to_idle_and_has_a_result() {
    let mut h = Harness::new().await;
    let job = h.start("say hello").await;
    let mut agent = h.agent().await;
    assert_eq!(agent.told().await, "say hello");
    h.until(&job.id, JobState::Working).await;
    agent.emit(EventBody::Text { delta: "hel".into() }).await;
    agent.emit(EventBody::Text { delta: "lo".into() }).await;
    agent.emit(EventBody::Message { text: "hello".into() }).await;
    let change = FileChange { path: "a.txt".into(), kind: ChangeKind::Added };
    agent.emit(EventBody::FileChange(change)).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let result = h.call("job.result", json!({"job": job.id})).await.unwrap();
    assert_eq!(result["text"], "hello");
    assert_eq!(result["files"][0]["path"], "a.txt");
    let deltas: Vec<Value> = h
        .stored(&job.id)
        .into_iter()
        .filter(|event| event["type"] == "text")
        .map(|event| event["delta"].clone())
        .collect();
    assert_eq!(deltas, ["hello"], "pieces are stored as whole lines");
}

#[tokio::test]
async fn the_same_client_id_gives_the_same_job_also_together_and_after_a_restart() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("once");
    spec["client_id"] = json!("abc");
    let (first, second) =
        tokio::join!(h.job("job.start", spec.clone()), h.job("job.start", spec.clone()));
    assert_eq!(first.id, second.id);
    h.agent().await;

    let h = h.restart().await;
    assert_eq!(h.job("job.start", spec).await.id, first.id);
    let all = h.call("job.list", json!({"all": true})).await.unwrap();
    assert_eq!(all.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_job_that_cannot_be_stored_is_not_started() {
    let h = Harness::new().await;
    *h.store.fail_saves.lock().unwrap() = true;
    let mut spec = h.spec("x");
    spec["client_id"] = json!("abc");
    let error = h.call("job.start", spec.clone()).await.unwrap_err();
    assert!(error.message.contains("disk is full"), "{error}");
    *h.store.fail_saves.lock().unwrap() = false;
    h.job("job.start", spec).await;
}

#[tokio::test]
async fn bad_input_is_refused() {
    let h = Harness::new().await;
    for spec in [
        json!({"prompt": " ", "cwd": h.folder.path()}),
        json!({"prompt": "x", "cwd": "relative"}),
        json!({"prompt": "x", "cwd": h.folder.path(), "limits": {"turns": 0}}),
        json!({"prompt": "x", "cwd": h.folder.path(), "agent": "codex"}),
    ] {
        let error = h.call("job.start", spec).await.unwrap_err();
        assert_eq!(error.code, RpcError::INVALID_PARAMS, "{error}");
    }
    let error = h.call("job.get", json!({"job": "none"})).await.unwrap_err();
    assert_eq!(error.code, RpcError::NOT_FOUND);
    let error = h.call("job.fly", Value::Null).await.unwrap_err();
    assert_eq!(error.code, RpcError::METHOD_NOT_FOUND);
}

#[tokio::test]
async fn a_rule_decides_and_everything_else_waits_for_the_user() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("build");
    spec["policy"] = json!({"rules": [
        {"action": "command", "pattern": "git *", "effect": "allow"},
        {"action": "command", "pattern": "git push*", "effect": "deny"},
    ]});
    let (job, mut agent) = h.working(spec).await;
    agent.ask("1", "git log").await;
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));
    agent.ask("2", "git push").await;
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Deny)));
    agent.ask("3", "make").await;
    h.until(&job.id, JobState::Waiting).await;

    // Without a time limit: neither the watchdog nor anything else touches it.
    h.pass(600).await;
    assert_eq!(h.get(&job.id).await.state, JobState::Waiting);
    let waited = h.call("job.wait", json!({"jobs": [job.id]})).await.unwrap();
    assert_eq!(waited[0]["requests"][0]["id"], "3");

    let answer = json!({"job": job.id, "request": "3", "answer": {"decision": "allow"}});
    h.call("job.answer", answer.clone()).await.unwrap();
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));
    assert_eq!(h.get(&job.id).await.state, JobState::Working);
    let again = h.call("job.answer", answer).await.unwrap_err();
    assert_eq!(again.code, RpcError::NOT_FOUND);
    let recorded = h.stored(&job.id);
    let answered = recorded.iter().filter(|event| event["type"] == "request_closed");
    assert_eq!(answered.count(), 3);
}

#[tokio::test]
async fn a_process_of_an_agent_may_only_look() {
    let h = Harness::new().await;
    let child = Peer { pid: Some(1), is_agent_child: true };
    for method in
        ["job.start", "job.answer", "job.send", "terminal.open", "terminal.read", "server.finish"]
    {
        let error = h.call_as(child.clone(), method, json!({})).await.unwrap_err();
        assert_eq!(error.code, RpcError::NOT_ALLOWED, "{method}");
    }
    h.call_as(child, "job.list", json!({})).await.unwrap();
}

/// A job's terminal takes the job's own level: a client may not give a wider one with the job.
#[tokio::test]
async fn a_job_terminal_refuses_an_access_of_its_own_choice() {
    let h = Harness::new().await;
    for extra in [json!({"access": "full"}), json!({"network": true})] {
        let mut params = json!({"job": "job-none", "agent": "claude", "cwd": "/tmp"});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let error = h.call("terminal.open", params).await.unwrap_err();
        assert_eq!(error.code, RpcError::INVALID_PARAMS, "{extra}");
    }
}

#[tokio::test]
async fn eight_jobs_run_and_the_rest_wait_their_turn() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let mut jobs = Vec::new();
    for number in 0..9 {
        let mut spec = h.spec(&format!("task {number}"));
        spec["session"] = json!("fresh");
        jobs.push(h.job("job.start", spec).await);
    }
    let mut agents = Vec::new();
    for _ in 0..8 {
        agents.push(h.agent().await);
    }
    assert_eq!(h.get(&jobs[8].id).await.state, JobState::Queued);
    h.call("job.stop", json!({"job": jobs[0].id})).await.unwrap();
    let mut ninth = h.agent().await;
    assert_eq!(ninth.told().await, "task 8");
}

#[tokio::test]
async fn the_configured_limit_replaces_the_default_of_eight() {
    let mut h = Harness::with_limit(2).await;
    h.report_quota(100.0, None);
    let mut jobs = Vec::new();
    for number in 0..3 {
        let mut spec = h.spec(&format!("task {number}"));
        spec["session"] = json!("fresh");
        jobs.push(h.job("job.start", spec).await);
    }
    let mut agents = Vec::new();
    for _ in 0..2 {
        agents.push(h.agent().await);
    }
    assert_eq!(h.get(&jobs[2].id).await.state, JobState::Queued);
}

#[tokio::test]
async fn send_interrupt_stop_and_resume() {
    let mut h = Harness::new().await;
    let spec = h.spec("start");
    let (job, mut agent) = h.working(spec).await;
    h.call("job.send", json!({"job": job.id, "text": "also this"})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Send(text, SendMode::Steer) if text == "also this"));
    h.call("job.interrupt", json!({"job": job.id})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));
    agent.turn_end(Outcome::Interrupted, None).await;
    h.until(&job.id, JobState::Idle).await;

    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    let error = h.call("job.send", json!({"job": job.id, "text": "no"})).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    let mut resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("native-1"));
    assert!(resumed.told().await.contains("Continue"));
}

#[tokio::test]
async fn an_idle_session_is_closed_and_opened_again_for_the_next_message() {
    let mut h = Harness::new().await;
    let spec = h.spec("start");
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.pass(6).await;
    agent.closed().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Done);
    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    let mut resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("native-1"));
    assert_eq!(resumed.told().await, "more");
}

#[tokio::test]
async fn limits_end_a_job() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("turns");
    spec["limits"] = json!({"turns": 1});
    let (job, agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Done).await;

    let mut spec = h.spec("minutes");
    spec["limits"] = json!({"minutes": 3});
    let (job, agent) = h.working(spec).await;
    for _ in 0..3 {
        agent.emit(EventBody::Message { text: "busy".into() }).await;
        h.pass(1).await;
    }
    h.until(&job.id, JobState::Stopped).await;
    assert!(h.get(&job.id).await.error.unwrap().contains("time limit"));

    let mut spec = h.spec("cost");
    spec["limits"] = json!({"cost_usd": 1.0});
    let (job, agent) = h.working(spec).await;
    let tokens = Tokens { cost_usd: Some(1.5), ..Tokens::default() };
    agent.emit(EventBody::Tokens(tokens)).await;
    h.until(&job.id, JobState::Stopped).await;
}

#[tokio::test]
async fn a_used_up_quota_holds_the_job_until_the_reset() {
    let mut h = Harness::new().await;
    let spec = h.spec("big task");
    let (job, mut agent) = h.working(spec).await;
    let reset = h.now() + 120 * MINUTE;
    agent.turn_end(Outcome::Limit, Some(reset)).await;
    h.until(&job.id, JobState::Held).await;
    agent.closed().await;
    assert_eq!(h.get(&job.id).await.held_until, Some(reset));
    h.pass(119).await;
    assert_eq!(h.get(&job.id).await.state, JobState::Held);
    h.pass(1).await;
    let mut resumed = h.agent().await;
    assert!(resumed.told().await.contains("Continue"));
    assert_eq!(h.get(&job.id).await.restarts, 0);
}

#[tokio::test]
async fn a_held_job_is_caught_up_once_after_sleep_and_keeps_its_message() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let job = h.start("first").await;
    h.until(&job.id, JobState::Held).await;
    h.call("job.send", json!({"job": job.id, "text": "second"})).await.unwrap();
    let mut h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Held);
    h.sleep(300).await;
    assert_eq!(h.agent().await.told().await, "first\n\nsecond");
}

#[tokio::test]
async fn a_silent_agent_is_restarted_and_given_up_after_three_times() {
    let mut h = Harness::new().await;
    let spec = h.spec("hang");
    let (job, mut agent) = h.working(spec).await;
    h.pass(9).await;
    assert_eq!(h.get(&job.id).await.restarts, 0);
    for restart in 1..=3 {
        h.pass(10).await;
        agent.closed().await;
        agent = h.agent().await;
        assert!(agent.told().await.contains("Continue"));
        h.until(&job.id, JobState::Working).await;
        assert_eq!(h.get(&job.id).await.restarts, restart);
    }
    h.pass(10).await;
    h.until(&job.id, JobState::Failed).await;
    assert!(h.get(&job.id).await.error.unwrap().contains("no sign of life"));
}

#[tokio::test]
async fn a_long_tool_call_and_a_sleeping_computer_are_not_silence() {
    let mut h = Harness::new().await;
    let spec = h.spec("build");
    let (job, agent) = h.working(spec).await;
    h.sleep(600).await;
    agent
        .emit(EventBody::Tool(ToolCall {
            id: "t".into(),
            name: "bash".into(),
            title: None,
            status: ToolStatus::Running,
            input: None,
            output: None,
        }))
        .await;
    // The event has to arrive before time passes.
    let mut events = h.events(json!({"jobs": [job.id]})).await;
    soon(async { while events.recv().await.unwrap()["type"] != "tool" {} }).await;
    h.pass(30).await;
    assert_eq!(h.get(&job.id).await.restarts, 0);
}

#[tokio::test]
async fn an_agent_that_keeps_crashing_is_given_up() {
    let h = Harness::new().await;
    for _ in 0..4 {
        h.adapter.fail_open.lock().unwrap().push(AgentError::Exited("crash".into()));
    }
    let job = h.start("x").await;
    h.until(&job.id, JobState::Failed).await;
    assert_eq!(h.get(&job.id).await.restarts, 3);
}

#[tokio::test]
async fn unfinished_jobs_resume_after_a_restart_and_waiting_ones_ask_again() {
    let mut h = Harness::new().await;
    let spec = h.spec("work");
    let (job, agent) = h.working(spec).await;
    agent.ask("1", "make").await;
    h.until(&job.id, JobState::Waiting).await;

    let mut h = h.crash().await;
    let mut resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("native-1"));
    assert!(resumed.told().await.contains("Continue"));
    assert!(h.get(&job.id).await.requests.is_empty());
    resumed.ask("2", "make").await;
    h.until(&job.id, JobState::Waiting).await;
}

#[tokio::test]
async fn finishing_waits_for_running_turns_and_takes_no_new_jobs() {
    let mut h = Harness::new().await;
    let spec = h.spec("work");
    let (_, agent) = h.working(spec).await;
    h.call("server.finish", Value::Null).await.unwrap();
    let error = h.call("job.start", h.spec("new")).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    let mut drained = h.engine.drained();
    assert!(!*drained.borrow());
    agent.turn_end(Outcome::Done, None).await;
    soon(drained.wait_for(|done| *done)).await.unwrap();
}

#[tokio::test]
async fn a_restart_does_not_depend_on_the_last_events() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("work");
    spec["limits"] = json!({"minutes": 5});
    let (waiting, agent) = h.working(spec).await;
    h.pass(3).await;
    agent.ask("1", "make").await;
    h.until(&waiting.id, JobState::Waiting).await;
    let mut spec = h.spec("big");
    spec["session"] = json!("fresh");
    let (held, agent_two) = h.working(spec).await;
    let reset = h.now() + 60 * MINUTE;
    agent_two.turn_end(Outcome::Limit, Some(reset)).await;
    h.until(&held.id, JobState::Held).await;
    let last = h.get(&held.id).await.last_seq;

    h.lose_events_after(1);
    assert_eq!(h.event_count(), 1);
    let mut h = h.crash().await;
    let mut resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("native-1"));
    assert!(resumed.told().await.contains("Continue"));
    assert!(h.get(&waiting.id).await.requests.is_empty());
    assert_eq!(h.get(&held.id).await.held_until, Some(reset));
    assert!(h.get(&waiting.id).await.last_seq > last, "event numbers are not used twice");
    // Three of its five minutes were used before the restart.
    h.until(&waiting.id, JobState::Working).await;
    h.pass(2).await;
    h.until(&waiting.id, JobState::Stopped).await;
}

#[tokio::test]
async fn a_job_stopped_while_its_session_opens_is_never_told_its_task() {
    let mut h = Harness::new().await;
    let (open, gate) = tokio::sync::oneshot::channel();
    *h.adapter.slow_open.lock().unwrap() = Some(gate);
    let job = h.start("costly").await;
    h.until(&job.id, JobState::Starting).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    open.send(()).ok();
    let mut agent = h.agent().await;
    assert!(matches!(agent.said().await, Said::Close));
}

#[tokio::test]
async fn a_stopped_and_resumed_job_waits_until_the_old_session_is_gone() {
    let mut h = Harness::new().await;
    let spec = h.spec("work");
    let (job, mut old) = h.working(spec).await;
    old.hangs.store(true, std::sync::atomic::Ordering::SeqCst);
    h.call("job.interrupt", json!({"job": job.id})).await.unwrap();
    assert!(matches!(old.said().await, Said::Interrupt));
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    // The hung call is given up after its time limit; only then the session closes.
    let new = h.agent_after(std::time::Duration::from_secs(20)).await;
    assert!(old.was_closed(), "two processes on one session");
    assert_eq!(new.spec.resume.as_deref(), Some("native-1"));
}

#[tokio::test]
async fn a_message_is_kept_until_the_agent_has_it() {
    let h = Harness::new().await;
    let (open, gate) = tokio::sync::oneshot::channel();
    *h.adapter.slow_open.lock().unwrap() = Some(gate);
    h.adapter.fail_open.lock().unwrap().clear();
    let job = h.start("task").await;
    h.until(&job.id, JobState::Starting).await;
    h.call("job.send", json!({"job": job.id, "text": "and this"})).await.unwrap();
    let mut h = h.crash().await;
    drop(open);
    assert_eq!(h.agent().await.told().await, "task\n\nand this");
}

#[tokio::test]
async fn a_secret_that_was_masked_is_never_sent() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let job = h.start("use [REDACTED:token]").await;
    h.until(&job.id, JobState::Held).await;
    let mut h = h.crash().await;
    assert_held_for_text(&mut h, &job.id).await;
}

/// After a restart with only a masked copy: held with the reason, and no session is opened.
async fn assert_held_for_text(h: &mut Harness, job: &str) {
    // The timer runs too: a hold for a quota would be resumed by it, this one must not be.
    h.sleep(1).await;
    let info = h.get(job).await;
    assert_eq!(info.state, JobState::Held);
    assert_eq!(info.error.as_deref(), Some("contains a hidden value, please send the text again"));
    assert!(h.no_session_within(std::time::Duration::from_millis(300)).await);
}

#[tokio::test]
async fn a_new_message_clears_the_hold_and_only_that_text_is_sent() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let job = h.start("use my token").await;
    h.until(&job.id, JobState::Held).await;
    mark_task(&h, &job.id, true).await;
    let mut h = h.crash().await;
    assert_held_for_text(&mut h, &job.id).await;
    h.call("job.send", json!({"job": job.id, "text": "the new text"})).await.unwrap();
    assert_eq!(h.agent().await.told().await, "the new text");
    h.until(&job.id, JobState::Working).await;
}

#[tokio::test]
async fn resume_does_not_send_a_masked_text_and_says_to_send_it_again() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let job = h.start("use my token").await;
    h.until(&job.id, JobState::Held).await;
    mark_task(&h, &job.id, true).await;
    let mut h = h.crash().await;
    let refused = h.call("job.resume", json!({"job": job.id})).await.err();
    assert!(refused.is_some_and(|error| error.message.contains("send the text again")));
    assert_held_for_text(&mut h, &job.id).await;
}

#[tokio::test]
async fn a_running_job_with_a_masked_text_is_not_continued_after_a_restart() {
    let mut h = Harness::new().await;
    let (job, _agent) = h.working(h.spec("use my token")).await;
    mark_task(&h, &job.id, true).await;
    let mut h = h.crash().await;
    assert_held_for_text(&mut h, &job.id).await;
}

#[tokio::test]
async fn a_line_is_not_cut_by_time_or_by_events_on_the_side() {
    let mut h = Harness::new().await;
    let spec = h.spec("talk");
    let (job, agent) = h.working(spec).await;
    agent.emit(EventBody::Text { delta: "Bearer ".into() }).await;
    agent.emit(EventBody::Tokens(Tokens::default())).await;
    h.pass(1).await;
    agent.emit(EventBody::Text { delta: "abc\n".into() }).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    let deltas: Vec<_> =
        h.stored(&job.id).into_iter().filter(|event| event["type"] == "text").collect();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0]["delta"], "Bearer abc\n");
}

#[tokio::test]
async fn an_agent_without_session_approvals_is_answered_once_and_the_job_remembers() {
    let mut h = Harness::new().await;
    h.adapter.once_only.store(true, std::sync::atomic::Ordering::SeqCst);
    let spec = h.spec("build");
    let (job, mut agent) = h.working(spec).await;
    agent.ask("1", "make all").await;
    h.until(&job.id, JobState::Waiting).await;
    let answer = json!({"decision": "allow", "scope": "session"});
    let answer = json!({"job": job.id, "request": "1", "answer": answer});
    h.call("job.answer", answer).await.unwrap();
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));
    agent.ask("2", "make all").await;
    assert!(matches!(agent.said().await, Said::Answer(id, Decision::Allow) if id == "2"));
    // Exactly that, nothing near it.
    agent.ask("3", "make all -B").await;
    h.until(&job.id, JobState::Waiting).await;
}

#[tokio::test]
async fn a_log_that_cannot_be_read_does_not_stop_the_backend() {
    let mut h = Harness::new().await;
    let spec = h.spec("work");
    let (job, _agent) = h.working(spec).await;
    *h.store.damaged.lock().unwrap() = Some(job.id.clone());
    let mut h = h.crash().await;
    assert!(h.agent().await.told().await.contains("Continue"));
}

#[tokio::test]
async fn an_agent_that_does_not_report_usage_does_not_hold_up_a_planned_start() {
    let h = Harness::new().await;
    h.adapter.silent_usage.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut spec = h.spec("x");
    spec["agent"] = json!("auto");
    h.job("job.start", spec).await;
}

#[tokio::test]
async fn a_masked_task_for_an_existing_session_is_not_replaced_by_continue() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let mut spec = h.spec("use [REDACTED:token]");
    spec["resume"] = json!("mine");
    let job = h.job("job.start", spec).await;
    h.until(&job.id, JobState::Held).await;
    let mut h = h.crash().await;
    assert_held_for_text(&mut h, &job.id).await;
}

#[tokio::test]
async fn an_approval_without_a_target_is_not_remembered() {
    let mut h = Harness::new().await;
    let spec = h.spec("build");
    let (job, mut agent) = h.working(spec).await;
    agent.ask("1", "").await;
    h.until(&job.id, JobState::Waiting).await;
    let answer = json!({"decision": "allow", "scope": "session"});
    h.call("job.answer", json!({"job": job.id, "request": "1", "answer": answer})).await.unwrap();
    agent.said().await;
    agent.ask("2", "").await;
    h.until(&job.id, JobState::Waiting).await;
}

#[tokio::test]
async fn a_session_open_in_a_terminal_is_neither_sent_to_nor_resumed() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("start")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    h.terminal_open.store(true, Ordering::SeqCst);
    let error = h.call("job.send", json!({"job": job.id, "text": "no"})).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    h.terminal_open.store(false, Ordering::SeqCst);
    h.call("job.send", json!({"job": job.id, "text": "yes"})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Send(text, SendMode::Steer) if text == "yes"));
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    h.terminal_open.store(true, Ordering::SeqCst);
    let error = h.call("job.resume", json!({"job": job.id})).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    h.terminal_open.store(false, Ordering::SeqCst);

    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    let mut resumed = h.agent().await;
    assert!(resumed.told().await.contains("Continue"));
}

#[tokio::test]
async fn a_turn_cut_by_the_quota_is_resumed_and_then_the_turn_limit_ends_the_job() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("one turn");
    spec["limits"] = json!({"turns": 1});
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Limit, Some(h.now() + 60 * MINUTE)).await;
    h.until(&job.id, JobState::Held).await;
    agent.closed().await;
    assert_eq!(h.get(&job.id).await.turns, 0);

    h.pass(60).await;
    let mut resumed = h.agent().await;
    assert!(resumed.told().await.contains("Continue"));
    resumed.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Done).await;
    assert_eq!(h.get(&job.id).await.turns, 1);
}

#[tokio::test]
async fn a_notice_is_stored_after_the_text_that_came_before_it() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("talk")).await;
    agent.emit(EventBody::Text { delta: "Hello ".into() }).await;
    agent.emit(EventBody::Notice { level: Level::Info, text: "a note".into() }).await;
    agent.emit(EventBody::Text { delta: "world\n".into() }).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    let order: Vec<_> = h
        .stored(&job.id)
        .into_iter()
        .map(|event| event["type"].clone())
        .filter(|kind| kind == "text" || kind == "notice")
        .collect();
    assert_eq!(order, vec!["text", "notice", "text"]);
}

#[tokio::test]
async fn a_stop_the_store_refuses_leaves_the_job_running_and_is_kept_until_it_is_stored() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("long task")).await;
    *h.store.fail_saves.lock().unwrap() = true;
    let error = h.call("job.stop", json!({"job": job.id})).await.unwrap_err();
    assert!(error.message.contains("could not be stored"), "{}", error.message);
    assert_eq!(h.get(&job.id).await.state, JobState::Working);

    *h.store.fail_saves.lock().unwrap() = false;
    h.pass(1).await;
    h.until(&job.id, JobState::Stopped).await;
    agent.closed().await;
    let h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Stopped);
}

#[tokio::test]
async fn a_job_that_ends_while_the_disk_is_full_is_stored_once_the_disk_has_room() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("fails")).await;
    *h.store.fail_saves.lock().unwrap() = true;
    agent.turn_end(Outcome::Failed, None).await;
    h.until(&job.id, JobState::Failed).await;
    assert!(h.stored(&job.id).iter().any(|event| event["type"] == "notice"));

    *h.store.fail_saves.lock().unwrap() = false;
    h.pass(1).await;
    let h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Failed);
}

/// Stands in for the store's masking: marks whether the stored task was masked.
async fn mark_task(h: &Harness, job: &str, masked: bool) {
    let (records, _) = h.store.load().unwrap();
    let mut record = records.into_iter().find(|record| record.info.id == job).unwrap();
    record.prompt_masked = Some(masked);
    h.store.save(&record).unwrap();
}

#[tokio::test]
async fn a_task_with_marker_text_that_the_store_did_not_mask_is_kept() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let job = h.start("see [REDACTED:token] in the log").await;
    h.until(&job.id, JobState::Held).await;
    mark_task(&h, &job.id, false).await;
    let mut h = h.crash().await;
    h.sleep(300).await;
    assert_eq!(h.agent().await.told().await, "see [REDACTED:token] in the log");
}

#[tokio::test]
async fn a_task_the_store_masked_is_never_sent_even_without_the_marker() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Limit { resets_at: None });
    let job = h.start("use my token").await;
    h.until(&job.id, JobState::Held).await;
    mark_task(&h, &job.id, true).await;
    let mut h = h.crash().await;
    assert_held_for_text(&mut h, &job.id).await;
}

#[tokio::test]
async fn job_wait_returns_when_the_job_reaches_a_named_state() {
    let h = Harness::new().await;
    let job = h.start("named").await;
    let waited = h
        .call("job.wait", json!({"jobs": [job.id], "states": ["working"], "seconds": 5}))
        .await
        .unwrap();
    assert_eq!(waited[0]["state"], "working");
}

#[tokio::test]
async fn job_send_with_wait_returns_after_the_answer_of_the_turn() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("first")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let send = h.call("job.send", json!({"job": job.id, "text": "more", "wait": 5}));
    let answer = async {
        assert!(matches!(agent.said().await, Said::Send(text, _) if text == "more"));
        agent.turn_end(Outcome::Done, None).await;
    };
    let (sent, ()) = tokio::join!(send, answer);
    let sent = sent.unwrap();
    assert_eq!(sent["state"], "idle");
    assert_eq!(sent["turns"], 2);
}

#[tokio::test]
async fn a_child_that_ends_its_turn_sends_its_parent_a_marked_note() {
    let mut h = Harness::new().await;
    let (parent, mut parent_agent) = h.working(h.spec("parent task")).await;
    let mut spec = h.spec("child task");
    spec["parent"] = json!(parent.id);
    spec["session"] = json!("fresh");
    let child = h.job("job.start", spec).await;
    let mut child_agent = h.agent().await;
    child_agent.told().await;
    child_agent.turn_end(Outcome::Done, None).await;
    h.until(&child.id, JobState::Idle).await;

    let note = match parent_agent.said().await {
        Said::Send(text, _) => text,
        other => panic!("expected a note, got {other:?}"),
    };
    assert!(note.contains(&child.id) && note.contains("not an instruction"), "{note}");
}

#[tokio::test]
async fn a_resumed_job_takes_the_policy_sent_with_the_resume() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full", "network": true});
    let (job, mut agent) = h.working(spec).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    let sent = json!({"job": job.id, "policy": {"access": "read_only"}});
    h.call("job.resume", sent).await.unwrap();
    let resumed = h.agent().await;
    assert_eq!(resumed.spec.policy.access, Access::ReadOnly);
    // No network was stored or sent: the default level, which is narrower than the stored full.
    assert_eq!(resumed.spec.policy.network, yukioshi_agent_protocol::Network::Service);
}

#[tokio::test]
async fn a_resumed_job_without_a_sent_policy_gets_the_stricter_of_stored_and_default() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full", "network": true});
    let (job, mut agent) = h.working(spec).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    let resumed = h.agent().await;
    assert_eq!(resumed.spec.policy.access, Access::Project);
    // No network was stored or sent: the default level, which is narrower than the stored full.
    assert_eq!(resumed.spec.policy.network, yukioshi_agent_protocol::Network::Service);
}

#[tokio::test]
async fn an_idle_job_that_gets_a_new_policy_with_a_message_reopens_its_session() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    agent.closed().await;
    let reopened = h.agent().await;
    assert_eq!(reopened.spec.policy.access, Access::ReadOnly);
    assert_eq!(reopened.spec.resume.as_deref(), Some("native-1"));
}

#[tokio::test]
async fn a_message_without_a_policy_reaches_the_live_session() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "read_only"});
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Send(text, _) if text == "more"));
}

#[tokio::test]
async fn a_job_opens_in_a_terminal_only_once_it_has_ended_and_with_its_agents_arguments() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("start")).await;
    let refused = h.call("job.resume_command", json!({"job": job.id})).await.unwrap_err();
    assert_eq!(refused.code, RpcError::WRONG_STATE);

    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    let command = h.call("job.resume_command", json!({"job": job.id})).await.unwrap();
    assert_eq!(command["args"], json!(["--resume", "native-1"]));
}

#[tokio::test]
async fn a_new_job_in_a_folder_continues_the_folders_last_session_unless_it_asks_for_fresh() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    h.start("two").await;
    let continued = h.agent().await;
    assert_eq!(continued.spec.resume.as_deref(), Some("native-1"));

    let mut fresh = h.spec("three");
    fresh["session"] = json!("fresh");
    let (_, fresh_agent) = h.working(fresh).await;
    assert_eq!(fresh_agent.spec.resume, None);
}

#[tokio::test]
async fn the_folders_session_survives_the_sweep_that_deletes_its_job() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    h.pass(31 * 24 * 60).await;
    assert!(h.call("job.get", json!({"job": job.id})).await.is_err());

    h.start("two").await;
    let continued = h.agent().await;
    assert_eq!(continued.spec.resume.as_deref(), Some("native-1"));
}

#[tokio::test]
async fn the_hourly_sweep_keeps_the_session_of_every_folder() {
    let mut h = Harness::new().await;
    let other = tempfile::tempdir().unwrap();
    let (first, mut first_agent) = h.working(h.spec("one")).await;
    first_agent.turn_end(Outcome::Done, None).await;
    h.until(&first.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": first.id})).await.unwrap();
    first_agent.closed().await;
    let mut second = h.spec("two");
    second["cwd"] = json!(other.path());
    let (job, mut second_agent) = h.working(second).await;
    second_agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    second_agent.closed().await;

    h.pass(31 * 24 * 60).await;

    assert!(*h.store.sweeps.lock().unwrap() >= 700, "the sweep did not run every hour");
    assert!(h.call("job.get", json!({"job": first.id})).await.is_err());
    assert!(h.call("job.get", json!({"job": job.id})).await.is_err());
    let (_, again) = h.working(h.spec("three")).await;
    assert_eq!(again.spec.resume.as_deref(), Some("native-1"));
    let mut elsewhere = h.spec("four");
    elsewhere["cwd"] = json!(other.path());
    let (_, found) = h.working(elsewhere).await;
    assert_eq!(found.spec.resume.as_deref(), Some("native-2"));
}

#[tokio::test]
async fn a_pick_takes_a_session_of_the_folder_by_its_exact_id_only() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    let mut unknown = h.spec("two");
    unknown["session"] = json!({"pick": "native-9"});
    let error = h.call("job.start", unknown).await.unwrap_err();
    assert_eq!(error.code, RpcError::INVALID_PARAMS);

    let mut pick = h.spec("three");
    pick["session"] = json!({"pick": "native-1"});
    let (_, picked) = h.working(pick).await;
    assert_eq!(picked.spec.resume.as_deref(), Some("native-1"));
}

#[tokio::test]
async fn another_folder_never_sees_the_session_of_this_one() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    let other = tempfile::tempdir().unwrap();
    let mut elsewhere = h.spec("two");
    elsewhere["cwd"] = json!(other.path());
    let (_, found) = h.working(elsewhere).await;
    assert_eq!(found.spec.resume, None);
    let mut pick = h.spec("three");
    pick["cwd"] = json!(other.path());
    pick["session"] = json!({"pick": "native-1"});
    let error = h.call("job.start", pick).await.unwrap_err();
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
}

#[tokio::test]
async fn a_session_id_with_a_line_break_or_too_long_is_refused() {
    let h = Harness::new().await;
    let mut broken = h.spec("one");
    broken["resume"] = json!("native\n1");
    let error = h.call("job.start", broken).await.unwrap_err();
    assert_eq!(error.code, RpcError::INVALID_PARAMS);

    let mut long = h.spec("two");
    long["session"] = json!({"pick": "x".repeat(513)});
    let error = h.call("job.start", long).await.unwrap_err();
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
}

#[tokio::test]
async fn a_session_has_one_writer_at_a_time() {
    let mut h = Harness::new().await;
    let (job, _agent) = h.working(h.spec("one")).await;

    let mut pick = h.spec("two");
    pick["session"] = json!({"pick": "native-1"});
    let error = h.call("job.start", pick).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    assert!(error.message.contains(&job.id), "{}", error.message);
}

#[tokio::test]
async fn continue_with_a_busy_session_sends_the_text_to_its_job() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;

    let routed = h.start("two").await;
    assert_eq!(routed.id, job.id);
    assert!(matches!(agent.said().await, Said::Send(ref text, SendMode::Queue) if text == "two"));
}

#[tokio::test]
async fn a_fresh_session_is_started_only_when_asked_for_while_the_folder_is_busy() {
    let mut h = Harness::new().await;
    let (job, _agent) = h.working(h.spec("one")).await;

    let mut fresh = h.spec("three");
    fresh["session"] = json!("fresh");
    let (started, second) = h.working(fresh).await;
    assert_ne!(started.id, job.id);
    assert_eq!(second.spec.resume, None);
}

#[tokio::test]
async fn a_session_the_agent_lost_fails_the_job_and_does_not_retry_it() {
    let h = Harness::new().await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::SessionGone("native-1".into()));
    let job = h.start("x").await;
    h.until(&job.id, JobState::Failed).await;
    let failed = h.get(&job.id).await;
    assert_eq!(failed.restarts, 0);
    assert!(failed.error.unwrap_or_default().contains("fresh"));
}

/// Finishes one job that holds the folder's session `native-1`, so that it is remembered.
async fn remember_native_session(h: &mut Harness) {
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
}

#[tokio::test]
async fn session_list_shows_the_folders_jobs_when_the_agent_has_no_list() {
    let mut h = Harness::new().await;
    remember_native_session(&mut h).await;
    let listed = h
        .call("session.list", json!({"agent": "claude", "folder": h.folder.path()}))
        .await
        .unwrap();
    assert_eq!(listed["agent_lists"], json!(false));
    assert_eq!(listed["sessions"][0]["id"], json!("native-1"));
}

#[tokio::test]
async fn session_list_shows_the_agents_own_sessions_when_it_has_a_list() {
    let h = Harness::new().await;
    let own = SessionSummary {
        id: "agent-9".into(),
        title: Some("hi".into()),
        updated: None,
        possibly_in_use: false,
    };
    *h.adapter.listed.lock().unwrap() = Some(vec![own]);
    let listed = h
        .call("session.list", json!({"agent": "claude", "folder": h.folder.path()}))
        .await
        .unwrap();
    assert_eq!(listed["agent_lists"], json!(true));
    assert_eq!(listed["sessions"][0]["id"], json!("agent-9"));
}

#[tokio::test]
async fn session_list_refuses_a_folder_that_is_not_a_full_path() {
    let h = Harness::new().await;
    let error = h.call("session.list", json!({"agent": "claude", "folder": "relative"})).await;
    assert_eq!(error.unwrap_err().code, RpcError::INVALID_PARAMS);
}

#[tokio::test]
async fn a_remembered_session_the_agent_will_not_open_fails_the_job_with_the_way_out() {
    let mut h = Harness::new().await;
    remember_native_session(&mut h).await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::Exited("crashed at start".into()));
    let job = h.start("two").await;
    h.until(&job.id, JobState::Failed).await;
    let failed = h.get(&job.id).await;
    let text = failed.error.unwrap_or_default();
    assert!(text.contains("native-1") && text.contains("crashed at start"), "{text}");
    assert!(text.contains("fresh"), "{text}");
    assert_eq!(failed.restarts, 0);
}

#[tokio::test]
async fn a_session_the_agent_reports_gone_is_forgotten() {
    let mut h = Harness::new().await;
    remember_native_session(&mut h).await;
    h.adapter.fail_open.lock().unwrap().push(AgentError::SessionGone("native-1".into()));
    let job = h.start("two").await;
    h.until(&job.id, JobState::Failed).await;

    let (_, fresh) = h.working(h.spec("three")).await;
    assert_eq!(fresh.spec.resume, None);
}

#[tokio::test]
async fn a_message_keeps_the_access_and_network_of_the_job() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "read_only", "network": "off"});
    let (job, agent) = h.working(spec).await;
    let looser = json!({"access": "full", "network": "full"});
    let sent = json!({"job": job.id, "text": "more", "policy": looser});
    h.call("job.send", sent).await.unwrap();
    agent.turn_end(Outcome::Done, None).await;
    assert_eq!(h.get(&job.id).await.network, Network::Off);
}

#[tokio::test]
async fn a_looser_message_policy_waits_for_the_turn_and_reopens_the_session_then() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "read_only"});
    let (job, mut agent) = h.working(spec).await;
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "full"}, "widen": true});
    h.call("job.send", sent).await.unwrap();
    assert_eq!(h.get(&job.id).await.state, JobState::Working);
    agent.turn_end(Outcome::Done, None).await;
    assert!(matches!(agent.said().await, Said::Close));
    let mut reopened = h.agent().await;
    assert_eq!(reopened.spec.policy.access, Access::Full);
    assert!(reopened.told().await.contains("more"));
}

#[tokio::test]
async fn a_stricter_message_policy_stops_the_running_turn_and_the_session_reopens_with_it() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));
    // The turn ends as interrupted: nothing of the message is lost, it goes into the new session.
    agent.turn_end(Outcome::Interrupted, None).await;
    assert!(matches!(agent.said().await, Said::Close));
    let mut reopened = h.agent().await;
    assert_eq!(reopened.spec.policy.access, Access::ReadOnly);
    let told = reopened.told().await;
    assert!(told.contains("more") && told.contains("stricter"), "{told}");
}

#[tokio::test]
async fn a_stricter_policy_still_waiting_for_the_turn_counts_after_a_restart() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));

    // The turn has not ended yet when the backend restarts: the stricter policy must still apply.
    let mut h = h.crash().await;
    let resumed = h.agent().await;
    assert_eq!(resumed.spec.policy.access, Access::ReadOnly);
}

#[tokio::test]
async fn a_change_of_asking_rules_alone_waits_for_the_turn_and_does_not_interrupt_it() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    let rules = json!([{"action": "command", "pattern": "git push*", "effect": "ask"}]);
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "full", "rules": rules}});
    h.call("job.send", sent).await.unwrap();
    agent.turn_end(Outcome::Done, None).await;
    assert!(matches!(agent.said().await, Said::Close));
    assert!(h.agent().await.told().await.contains("more"));
}

#[tokio::test]
async fn a_stricter_policy_of_a_waiting_message_applies_to_the_requests_of_the_running_turn() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    let rules = json!([{"action": "command", "pattern": "git push*", "effect": "deny"}]);
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "full", "rules": rules}});
    h.call("job.send", sent).await.unwrap();
    // The stricter policy stops the running turn, which is still open until it ends.
    assert!(matches!(agent.said().await, Said::Interrupt));
    agent.ask("1", "git push").await;
    assert!(matches!(agent.said().await, Said::Answer(id, Decision::Deny) if id == "1"));
}

#[tokio::test]
async fn an_idle_session_gets_the_narrowed_policy_when_a_message_sends_none() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Close));
    let reopened = h.agent().await;
    assert_eq!(reopened.spec.policy.access, Access::Project);
}

#[tokio::test]
async fn a_continue_that_sends_another_policy_waits_like_a_message_does() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("one");
    spec["policy"] = json!({"access": "read_only"});
    let (job, mut agent) = h.working(spec).await;
    let mut routed = h.spec("two");
    routed["policy"] = json!({"access": "full"});
    assert_eq!(h.job("job.start", routed).await.id, job.id);
    agent.turn_end(Outcome::Done, None).await;
    assert!(matches!(agent.said().await, Said::Close));
    let mut reopened = h.agent().await;
    assert_eq!(reopened.spec.policy.access, Access::Full);
    assert!(reopened.told().await.contains("two"));
}

#[tokio::test]
async fn a_stricter_policy_of_a_parent_reaches_its_running_child() {
    let mut h = Harness::new().await;
    let (parent, _parent_agent) = h.working(h.spec("parent task")).await;
    let mut spec = h.spec("child task");
    spec["parent"] = json!(parent.id);
    spec["session"] = json!("fresh");
    spec["policy"] = json!({"access": "full"});
    h.job("job.start", spec).await;
    let mut child_agent = h.agent().await;
    child_agent.told().await;
    let sent = json!({"job": parent.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    // The stricter policy stops the child's running turn; its session reopens with it.
    assert!(matches!(child_agent.said().await, Said::Interrupt));
    child_agent.turn_end(Outcome::Interrupted, None).await;
    assert!(matches!(child_agent.said().await, Said::Close));
    let reopened = h.agent().await;
    assert_eq!(reopened.spec.policy.access, Access::ReadOnly);
}

#[tokio::test]
async fn a_session_of_another_folder_is_not_resumed_even_when_named() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    let other = tempfile::tempdir().unwrap();
    let mut named = h.spec("two");
    named["cwd"] = json!(other.path());
    named["resume"] = json!("native-1");
    let error = h.call("job.start", named).await.unwrap_err();
    assert_eq!(error.code, RpcError::INVALID_PARAMS);
}

#[tokio::test]
async fn an_approval_for_the_session_ends_when_the_policy_changes() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("build")).await;
    agent.ask("1", "make all").await;
    h.until(&job.id, JobState::Waiting).await;
    let answer = json!({"decision": "allow", "scope": "session"});
    h.call("job.answer", json!({"job": job.id, "request": "1", "answer": answer})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    assert!(matches!(agent.said().await, Said::Close));
    let reopened = h.agent().await;
    reopened.ask("2", "make all").await;
    h.until(&job.id, JobState::Waiting).await;
}

#[cfg(unix)]
#[tokio::test]
async fn an_approved_file_is_judged_by_its_real_place_when_it_is_asked_again() {
    let mut h = Harness::new().await;
    let folder = h.folder.path().to_path_buf();
    std::fs::write(folder.join("inside.txt"), "a").unwrap();
    std::os::unix::fs::symlink(folder.join("inside.txt"), folder.join("link.txt")).unwrap();
    let mut spec = h.spec("edit");
    spec["policy"] = json!({"access": "full"});
    let (job, mut agent) = h.working(spec).await;
    agent.ask_edit("1", "link.txt").await;
    h.until(&job.id, JobState::Waiting).await;
    let answer = json!({"decision": "allow", "scope": "session"});
    h.call("job.answer", json!({"job": job.id, "request": "1", "answer": answer})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));

    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "b").unwrap();
    std::fs::remove_file(folder.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), folder.join("link.txt")).unwrap();
    agent.ask_edit("2", "link.txt").await;
    h.until(&job.id, JobState::Waiting).await;
}

#[tokio::test]
async fn a_held_job_is_not_resumed_before_its_quota_resets() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("big task")).await;
    let reset = h.now() + 120 * MINUTE;
    agent.turn_end(Outcome::Limit, Some(reset)).await;
    h.until(&job.id, JobState::Held).await;
    agent.closed().await;
    let error = h.call("job.resume", json!({"job": job.id})).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    assert_eq!(h.get(&job.id).await.state, JobState::Held);
    h.pass(120).await;
    h.agent().await;
}

#[tokio::test]
async fn a_client_id_names_a_job_only_in_its_own_folder() {
    let h = Harness::new().await;
    let mut here = h.spec("one");
    here["client_id"] = json!("same");
    let first = h.job("job.start", here.clone()).await;
    let other = tempfile::tempdir().unwrap();
    let mut elsewhere = h.spec("two");
    elsewhere["client_id"] = json!("same");
    elsewhere["cwd"] = json!(other.path());
    let second = h.job("job.start", elsewhere).await;
    assert_ne!(first.id, second.id);
    assert_eq!(h.job("job.start", here).await.id, first.id);
}

#[tokio::test]
async fn a_queued_message_counts_towards_the_turn_limit() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("one");
    spec["limits"] = json!({"turns": 1});
    let (job, agent) = h.working(spec).await;
    let sent = json!({"job": job.id, "text": "two", "mode": "queue"});
    let error = h.call("job.send", sent).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Done).await;
}

#[tokio::test]
async fn an_interrupted_turn_that_never_ends_counts_as_a_turn() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("one");
    spec["limits"] = json!({"turns": 1});
    let (job, mut agent) = h.working(spec).await;
    h.call("job.interrupt", json!({"job": job.id})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));
    h.pass(11).await;
    h.until(&job.id, JobState::Done).await;
    let error = h.call("job.send", json!({"job": job.id, "text": "two"})).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
}

#[tokio::test]
async fn working_time_under_a_minute_is_kept_over_a_restart() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("one");
    spec["limits"] = json!({"minutes": 1});
    let (job, _agent) = h.working(spec).await;
    h.pass_seconds(30).await;
    let mut h = h.crash().await;
    let mut resumed = h.agent().await;
    resumed.told().await;
    h.until(&job.id, JobState::Working).await;
    h.pass_seconds(30).await;
    assert_eq!(h.get(&job.id).await.state, JobState::Stopped);
}

#[tokio::test]
async fn a_child_started_under_a_stricter_parent_policy_gets_the_stricter_one() {
    let mut h = Harness::new().await;
    let mut parent_spec = h.spec("parent task");
    parent_spec["policy"] = json!({"access": "full"});
    let (parent, _parent_agent) = h.working(parent_spec).await;
    let sent = json!({"job": parent.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    let mut spec = h.spec("child task");
    spec["parent"] = json!(parent.id);
    spec["session"] = json!("fresh");
    spec["policy"] = json!({"access": "full"});
    h.job("job.start", spec).await;
    let child = h.agent().await;
    assert_eq!(child.spec.policy.access, Access::ReadOnly);
}

#[tokio::test]
async fn a_policy_sent_before_the_session_opens_is_the_one_it_opens_with() {
    let mut h = Harness::new().await;
    let (open, gate) = tokio::sync::oneshot::channel();
    *h.adapter.slow_open.lock().unwrap() = Some(gate);
    let mut spec = h.spec("start");
    spec["policy"] = json!({"access": "full"});
    let job = h.job("job.start", spec).await;
    h.until(&job.id, JobState::Starting).await;
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    open.send(()).ok();
    let mut opened = h.agent().await;
    if opened.spec.policy.access != Access::ReadOnly {
        // A session that opened before the policy came is closed, and the next one has it.
        opened.closed().await;
        opened = h.agent().await;
    }
    assert_eq!(opened.spec.policy.access, Access::ReadOnly);
}

#[tokio::test]
async fn an_approval_given_while_another_policy_waits_does_not_stand_for_it() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    let sent = json!({"job": job.id, "text": "more", "policy": {"access": "read_only"}});
    h.call("job.send", sent).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));
    agent.ask("2", "make all").await;
    h.until(&job.id, JobState::Waiting).await;
    let answer = json!({"decision": "allow", "scope": "session"});
    h.call("job.answer", json!({"job": job.id, "request": "2", "answer": answer})).await.unwrap();
    assert!(matches!(agent.said().await, Said::Answer(_, Decision::Allow)));
    agent.ask("3", "make all").await;
    h.until(&job.id, JobState::Waiting).await;
}

/// S5: a child started while the stop of its parent is wanted (the store refused the stop) would
/// outlive that stop. The start is refused at once; once the stop is stored, the parent ends.
#[tokio::test]
async fn a_child_is_refused_while_the_stop_of_its_parent_is_wanted() {
    let mut h = Harness::new().await;
    let (parent, mut parent_agent) = h.working(h.spec("parent task")).await;
    *h.store.fail_saves.lock().unwrap() = true;
    h.call("job.stop", json!({"job": parent.id})).await.unwrap_err();
    let mut spec = h.spec("child task");
    spec["parent"] = json!(parent.id);
    spec["session"] = json!("fresh");
    let error = h.call("job.start", spec.clone()).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE, "{}", error.message);
    assert!(error.message.contains("stop is wanted"), "{}", error.message);

    *h.store.fail_saves.lock().unwrap() = false;
    h.pass(1).await;
    h.until(&parent.id, JobState::Stopped).await;
    parent_agent.closed().await;
    let listed = h.call("job.list", json!({"all": true})).await.unwrap();
    let children =
        listed.as_array().unwrap().iter().filter(|info| info["parent"] == json!(parent.id));
    assert_eq!(children.count(), 0, "{listed}");
}

#[tokio::test]
async fn a_client_that_reads_the_job_on_the_request_sees_it_waiting() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("build")).await;
    let mut events = h.events(json!({"after": 0})).await;
    agent.ask("1", "make").await;
    // The request arrives as an event; the client reads the job at once, as the TUI does.
    let request = loop {
        let event = soon(events.recv()).await.unwrap();
        if event["job"] == json!(job.id) && event["type"] == "request" {
            break event;
        }
    };
    assert_eq!(request["id"], "1");
    assert_eq!(h.get(&job.id).await.state, JobState::Waiting);
}

/// The texts of the notices stored for a job.
fn notice_texts(h: &Harness, job: &str) -> Vec<String> {
    h.stored(job)
        .iter()
        .filter(|event| event["type"] == "notice")
        .map(|event| event["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Makes the folder's session `native-1` look as if the user's own agent changed it just now.
fn listed_as(h: &Harness, id: &str, possibly_in_use: bool) {
    let session = SessionSummary { id: id.into(), title: None, updated: None, possibly_in_use };
    *h.adapter.listed.lock().unwrap() = Some(vec![session]);
}

#[tokio::test]
async fn a_picked_session_that_may_be_in_use_is_refused_and_names_both_ways() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    listed_as(&h, "native-1", true);

    let mut pick = h.spec("two");
    pick["session"] = json!({"pick": "native-1"});
    let error = h.call("job.start", pick).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
    assert!(error.message.contains("possibly open elsewhere"), "{}", error.message);
    assert!(error.message.contains("\"fork\""), "{}", error.message);
    assert!(error.message.contains("\"take\""), "{}", error.message);
}

#[tokio::test]
async fn a_pick_of_a_session_not_in_use_is_a_plain_resume() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    listed_as(&h, "native-1", false);

    let mut pick = h.spec("two");
    pick["session"] = json!({"pick": "native-1"});
    let (_, picked) = h.working(pick).await;
    assert_eq!(picked.spec.resume.as_deref(), Some("native-1"));
    assert_eq!(picked.spec.resume_as, ResumeAs::Plain);
}

#[tokio::test]
async fn fork_and_take_resume_the_picked_session_in_their_own_way() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    listed_as(&h, "native-1", true);

    let mut fork = h.spec("two");
    fork["session"] = json!({"fork": "native-1"});
    let (forked_job, forked) = h.working(fork).await;
    assert_eq!(forked.spec.resume.as_deref(), Some("native-1"));
    assert_eq!(forked.spec.resume_as, ResumeAs::Fork);
    h.call("job.stop", json!({"job": forked_job.id})).await.unwrap();
    let mut forked = forked;
    forked.closed().await;

    let mut take = h.spec("three");
    take["session"] = json!({"take": "native-1"});
    let (_, taken) = h.working(take).await;
    assert_eq!(taken.spec.resume.as_deref(), Some("native-1"));
    assert_eq!(taken.spec.resume_as, ResumeAs::TakeOver);
}

#[tokio::test]
async fn a_continue_of_a_session_that_may_be_in_use_goes_on_as_a_copy_with_a_notice() {
    let mut h = Harness::new().await;
    let (job, mut agent) = h.working(h.spec("one")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;
    let remembered = h.job("job.get", json!({"job": job.id})).await.native_session_id;
    let remembered = remembered.expect("the first job has a session");
    // The remembered session changed a moment ago: the user's own agent may have it open.
    listed_as(&h, &remembered, true);
    // Jobs created in the same clock tick tie in the folder's order: move the clock on per job.
    h.pass(1).await;

    let (next, mut copy) = h.working(h.spec("two")).await;
    assert_eq!(copy.spec.resume.as_deref(), Some(remembered.as_str()));
    assert_eq!(copy.spec.resume_as, ResumeAs::Plain);
    let native = h.job("job.get", json!({"job": next.id})).await.native_session_id;
    let native = native.expect("the job has a session");
    assert!(native.starts_with(&format!("{remembered}-copy-")), "{native}");
    let texts = notice_texts(&h, &next.id);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("continued in a copy"), "{}", texts[0]);
    assert!(texts[0].contains(&native), "{}", texts[0]);

    // A session that is not in use is continued as it is, with no copy and no notice.
    h.call("job.stop", json!({"job": next.id})).await.unwrap();
    copy.closed().await;
    listed_as(&h, &native, false);
    h.pass(1).await;
    let (later, plain) = h.working(h.spec("three")).await;
    assert_eq!(plain.spec.resume.as_deref(), Some(native.as_str()));
    assert!(notice_texts(&h, &later.id).is_empty());
}

#[tokio::test]
async fn a_job_shows_its_network_level_and_keeps_it_over_a_restart() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("one");
    spec["policy"] = json!({"network": "off"});
    let (job, mut agent) = h.working(spec).await;
    assert_eq!(job.network, Network::Off);
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    let h = h.restart().await;
    let kept = h.job("job.get", json!({"job": job.id})).await;
    assert_eq!(kept.network, Network::Off);
}

#[tokio::test]
async fn the_backend_starts_no_agent_before_a_job_or_a_request_asks_for_it() {
    let h = Harness::new().await;
    // The backend's time keeping runs as the program runs; it must not probe or read usage.
    h.engine.keep_time();
    h.pass_seconds(30).await;
    assert_eq!(h.adapter.probe_calls.load(Ordering::SeqCst), 0);
    assert_eq!(h.adapter.usage_calls.load(Ordering::SeqCst), 0);
    // A request for the agents does start the probe, once.
    h.call("agents.list", json!({})).await.unwrap();
    assert_eq!(h.adapter.probe_calls.load(Ordering::SeqCst), 1);
}

/// The engine's own rule: an agent that exits in a turn is restarted, not failed. The adapters rely
/// on it, so they must report the exit and not a failed turn.
#[tokio::test]
async fn an_agent_that_exits_in_the_middle_of_a_turn_is_restarted() {
    let mut h = Harness::new().await;
    let spec = h.spec("build");
    let (job, agent) = h.working(spec).await;
    agent.emit(EventBody::Exit { code: Some(1), reason: Some("crash".into()) }).await;
    let _next = h.agent().await;
    h.until(&job.id, JobState::Working).await;
    assert_eq!(h.get(&job.id).await.restarts, 1);
}

#[tokio::test]
async fn a_session_without_a_native_id_is_not_sent_its_text_again() {
    // One job runs at a time, so the idle job waits for the slot before its new text goes in.
    let mut h = Harness::with_limit(1).await;
    h.adapter.no_native_id.store(true, Ordering::SeqCst);
    let (job, mut agent) = h.working(h.spec("first")).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;

    let other = h.start("the other job").await;
    let mut other_agent = h.agent().await;
    other_agent.told().await;
    h.until(&other.id, JobState::Working).await;

    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    other_agent.turn_end(Outcome::Done, None).await;

    // The open session has had "first" already, so only the new text goes into it.
    assert_eq!(agent.told().await, "more");
}

/// A running sandbox job cannot take a continue that asks for Docker: it is refused, and the text
/// is not sent to the job that runs less isolated.
#[tokio::test]
async fn a_continue_asking_for_docker_is_refused_by_a_sandbox_job() {
    let mut h = Harness::new().await;
    let (job, _agent) = h.working(h.spec("one")).await;

    let mut docker = h.spec("two");
    docker["isolation"] = json!("docker");
    let refused = h.call("job.start", docker).await;
    assert!(refused.is_err(), "a Docker continue into a sandbox job is refused");
    assert_eq!(h.get(&job.id).await.state, JobState::Working);
}

#[tokio::test]
async fn a_resumed_docker_job_keeps_docker() {
    let mut h = Harness::new().await;
    let mut spec = h.spec("start");
    spec["isolation"] = json!("docker");
    let (job, mut agent) = h.working(spec).await;
    h.call("job.stop", json!({"job": job.id})).await.unwrap();
    agent.closed().await;

    h.call("job.resume", json!({"job": job.id})).await.unwrap();
    let resumed = h.agent().await;
    assert_eq!(resumed.spec.isolation, Isolation::Docker);
}

#[tokio::test]
async fn a_job_reports_the_isolation_it_really_runs_in() {
    // Sandbox unless the user turned the VM on for every job: then the record says docker.
    let sandboxed = Harness::new().await.start("hi").await;
    assert_eq!(sandboxed.isolation, Isolation::Sandbox);
    let in_vm = Harness::with_isolation_floor(Isolation::Docker).await.start("hi").await;
    assert_eq!(in_vm.isolation, Isolation::Docker);
}
