//! Starting, answering and ending jobs.

mod support;

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use support::*;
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
    for method in ["job.start", "job.answer", "job.send", "terminal.open", "server.finish"] {
        let error = h.call_as(child.clone(), method, json!({})).await.unwrap_err();
        assert_eq!(error.code, RpcError::NOT_ALLOWED, "{method}");
    }
    h.call_as(child, "job.list", json!({})).await.unwrap();
}

#[tokio::test]
async fn eight_jobs_run_and_the_rest_wait_their_turn() {
    let mut h = Harness::new().await;
    h.report_quota(100.0, None);
    let mut jobs = Vec::new();
    for number in 0..9 {
        jobs.push(h.start(&format!("task {number}")).await);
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
    let spec = h.spec("big");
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
    let h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Failed);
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
    let h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Failed);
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
    let h = h.crash().await;
    assert_eq!(h.get(&job.id).await.state, JobState::Failed);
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
