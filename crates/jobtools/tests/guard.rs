//! The rights of a child never come from the caller, and every refusal of the task is tested.

mod support;

use serde_json::json;
use std::sync::Arc;
use support::{Fake, deny_jobs, grant, tools};
use yukioshi_agent_jobtools::guard::Limits;
use yukioshi_agent_jobtools::tools::{JobTools, View};

fn start(task: &str, agent: &str) -> serde_json::Value {
    json!({"agent": agent, "task": task})
}

fn secret_of(tools: &JobTools<Fake>, job: &str, minutes: u32) -> String {
    tools.register_root(job.into(), grant(minutes, Some(3.0))).expect("secret")
}

#[tokio::test]
async fn child_takes_folder_and_policy_from_parent_not_from_arguments() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 20);
    let args = json!({"agent": "codex", "task": "check", "cwd": "/etc", "policy": {"access": "full"}, "parent": "j9"});
    let reply = tools.call(&root, "job_start", &args).await.expect("started");
    assert!(reply.contains("\"state\":\"running\""), "{reply}");
    let started = fake.started();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].cwd.to_str(), Some("/work/project"));
    assert_eq!(started[0].parent, "j1");
}

#[tokio::test]
async fn a_policy_that_denies_jobs_is_refused_for_the_child() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let mut parent = grant(20, None);
    parent.policy = deny_jobs();
    let secret = tools.register_root("j1".into(), parent).expect("secret");
    let error = tools.call(&secret, "job_start", &start("x", "claude")).await.unwrap_err();
    assert!(error.contains("do not allow"), "{error}");
}

#[tokio::test]
async fn depth_is_two_levels_of_children() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    let child = tools.call(&root, "job_start", &start("a", "claude")).await.expect("child");
    let child_secret = fake.started()[0].secret.as_str().to_string();
    assert!(child.contains("j2"));
    let grand =
        tools.call(&child_secret, "job_start", &start("b", "codex")).await.expect("grandchild");
    assert!(grand.contains("j3"));
    let grand_secret = fake.started()[1].secret.as_str().to_string();
    let refused =
        tools.call(&grand_secret, "job_start", &start("c", "opencode")).await.unwrap_err();
    assert!(refused.contains("two levels"), "{refused}");
}

#[tokio::test]
async fn a_job_may_start_three_children_and_no_more() {
    let limits = Limits { max_running: 100, max_total: 100, ..Limits::default() };
    let fake = Fake::default();
    let tools = tools(fake.clone(), limits);
    let root = secret_of(&tools, "j1", 60);
    for _ in 0..3 {
        tools.call(&root, "job_start", &start("a", "claude")).await.expect("child");
    }
    let refused = tools.call(&root, "job_start", &start("a", "claude")).await.unwrap_err();
    assert!(refused.contains("maximum of children"), "{refused}");
}

#[tokio::test]
async fn running_and_total_limits_count_the_whole_family() {
    let limits = Limits { max_running: 3, ..Limits::default() };
    let fake = Fake::default();
    let tools = tools(fake.clone(), limits);
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "claude")).await.expect("first");
    tools.call(&root, "job_start", &start("a", "codex")).await.expect("second");
    let refused = tools.call(&root, "job_start", &start("a", "opencode")).await.unwrap_err();
    assert!(refused.contains("at once"), "{refused}");

    let small = Limits { max_total: 2, max_running: 100, ..Limits::default() };
    let tools = support::tools(fake.clone(), small);
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "claude")).await.expect("first");
    let refused = tools.call(&root, "job_start", &start("a", "codex")).await.unwrap_err();
    assert!(refused.contains("total limit"), "{refused}");
}

#[tokio::test]
async fn time_is_carved_out_of_the_parent() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 20);
    tools
        .call(&root, "job_start", &json!({"agent": "claude", "task": "a", "max_minutes": "500"}))
        .await
        .expect("first");
    assert_eq!(fake.started()[0].minutes, 20);
    let refused = tools.call(&root, "job_start", &start("b", "claude")).await.unwrap_err();
    assert!(refused.contains("no time left"), "{refused}");
}

#[tokio::test]
async fn cost_is_shared_between_the_children() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "claude")).await.expect("first");
    let first = fake.started()[0].cost_usd;
    assert_eq!(first, Some(1.0));
}

#[tokio::test]
async fn a_job_controls_only_its_own_children() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "claude")).await.expect("child");
    let other = secret_of(&tools, "j8", 60);
    let refused = tools.call(&other, "job_stop", &json!({"id": "j2"})).await.unwrap_err();
    assert!(refused.contains("not a child of yours"), "{refused}");
    tools.call(&root, "job_stop", &json!({"id": "j2"})).await.expect("own child stops");
}

#[tokio::test]
async fn ending_a_parent_ends_its_children_and_their_secrets() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "claude")).await.expect("child");
    let child_secret = fake.started()[0].secret.as_str().to_string();
    let mut stopped = tools.end(&"j1".to_string());
    stopped.sort();
    assert_eq!(stopped, vec!["j1".to_string(), "j2".to_string()]);
    let refused = tools.call(&child_secret, "job_list", &json!({})).await.unwrap_err();
    assert!(refused.contains("wrong or its job has ended"), "{refused}");
    let reused = tools.call(&root, "job_list", &json!({})).await.unwrap_err();
    assert!(reused.contains("ended"), "{reused}");
}

#[tokio::test]
async fn a_wrong_secret_gets_no_job_tools() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    secret_of(&tools, "j1", 60);
    let refused = tools.call("not-a-secret", "job_list", &json!({})).await.unwrap_err();
    assert!(refused.contains("no job tools"), "{refused}");
}

#[tokio::test]
async fn a_child_cannot_answer_a_question_that_waits_for_the_user() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "codex")).await.expect("child");
    fake.set_view(View {
        id: "j2".into(),
        state: "waiting".into(),
        text: None,
        agent: "codex".into(),
    });
    let refused =
        tools.call(&root, "job_send", &json!({"id": "j2", "message": "yes"})).await.unwrap_err();
    assert!(refused.contains("only the user"), "{refused}");
}

#[tokio::test]
async fn a_failed_start_frees_its_slot() {
    let fake = Fake { fail_start: true, ..Fake::default() };
    let tools = tools(fake.clone(), Limits { max_children: 1, ..Limits::default() });
    let root = secret_of(&tools, "j1", 60);
    let error = tools.call(&root, "job_start", &start("a", "claude")).await.unwrap_err();
    assert_eq!(error, "the engine refused");
    let again = tools.call(&root, "job_start", &start("a", "claude")).await;
    assert!(again.is_err() && !again.unwrap_err().contains("maximum"));
}

#[tokio::test]
async fn a_failed_stop_does_not_leave_other_jobs_running_and_is_retried() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    tools.call(&root, "job_start", &start("a", "claude")).await.expect("child j2");
    let child = fake.started()[0].secret.as_str().to_string();
    tools.call(&child, "job_start", &start("b", "claude")).await.expect("grandchild j3");
    fake.refuse_stop.lock().unwrap().push("j2".into());
    let failed = tools.call(&root, "job_stop", &json!({"id": "j2"})).await.unwrap_err();
    assert!(failed.contains("j2"), "{failed}");
    assert!(fake.stopped().contains(&"j3".to_string()), "{:?}", fake.stopped());
    fake.refuse_stop.lock().unwrap().clear();
    tools.call(&root, "job_stop", &json!({"id": "j2"})).await.expect("the retry stops j2");
    assert_eq!(fake.stopped().iter().filter(|id| *id == "j2").count(), 2);
}

#[tokio::test]
async fn a_child_whose_parent_ends_while_it_starts_is_stopped_at_once() {
    let fake = Fake::default();
    let tools = Arc::new(tools(fake.clone(), Limits::default()));
    let root = secret_of(&tools, "j1", 60);
    let ending = tools.clone();
    *fake.during_start.lock().unwrap() = Some(Box::new(move || {
        ending.end(&"j1".to_string());
    }));
    let refused = tools.call(&root, "job_start", &start("a", "claude")).await.unwrap_err();
    assert!(refused.contains("parent job ended"), "{refused}");
    assert!(fake.stopped().contains(&"j2".to_string()), "{:?}", fake.stopped());
}

#[tokio::test]
async fn a_child_whose_stop_failed_after_its_parent_ended_is_handed_out_again() {
    let fake = Fake::default();
    let tools = Arc::new(tools(fake.clone(), Limits::default()));
    let root = secret_of(&tools, "j1", 60);
    let ending = tools.clone();
    *fake.during_start.lock().unwrap() = Some(Box::new(move || {
        ending.end(&"j1".to_string());
    }));
    fake.refuse_stop.lock().unwrap().push("j2".into());
    let refused = tools.call(&root, "job_start", &start("a", "claude")).await.unwrap_err();
    assert!(refused.contains("parent job ended"), "{refused}");
    assert!(tools.end(&"j1".to_string()).contains(&"j2".to_string()));
    assert!(!tools.end(&"j1".to_string()).contains(&"j2".to_string()), "handed out once");
}

#[tokio::test]
async fn a_secret_of_another_job_is_refused_at_this_jobs_endpoint() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let root = secret_of(&tools, "j1", 60);
    let other = secret_of(&tools, "j8", 60);
    let refused = tools.call_at(&"j1".to_string(), &other, "job_list", &json!({})).await;
    assert!(refused.is_err(), "another job's secret must not work here");
    assert!(tools.call_at(&"j1".to_string(), &root, "job_list", &json!({})).await.is_ok());
    assert!(!tools.is_live_at(&"j1".to_string(), &other));
}

#[tokio::test]
async fn a_finished_root_gets_fresh_rights_when_it_starts_again() {
    let fake = Fake::default();
    let tools = tools(fake.clone(), Limits::default());
    let old = secret_of(&tools, "j1", 20);
    tools.end(&"j1".into());
    assert!(!tools.is_live(&old));
    let again = tools.register_root("j1".into(), grant(10, None)).expect("started again");
    assert!(tools.is_live(&again));
    assert!(!tools.is_live(&old), "the old secret must stay dead");
}
