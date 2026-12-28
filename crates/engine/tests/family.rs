//! Child jobs started through the job tools: their parent, their session, their end, and a restart.

mod support;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use support::*;
use yukioshi_agent_jobtools::{client, guard::Limits};
use yukioshi_agent_protocol::*;

/// Starts a job that may use the job tools.
async fn job_with_tools(h: &Harness, prompt: &str) -> JobInfo {
    let mut spec = h.spec(prompt);
    spec["job_tools"] = json!(true);
    h.job("job.start", spec).await
}

/// The endpoint the engine handed to the job's agent. On Windows it names a pipe with random digits,
/// so it cannot be put together from the job's id.
fn socket_of(agent: &Agent) -> PathBuf {
    agent.spec.job_tools.clone().expect("the job has its job tools").endpoint
}

/// Calls one job tool as the job that owns `secret`, over the job's own endpoint.
async fn tool(socket: &Path, secret: &str, name: &str, args: Value) -> Result<Value, String> {
    let mut client = client::connect(socket).await.map_err(|error| error.to_string())?;
    client.hello().await?;
    let params = json!({"secret": secret, "tool": name, "args": args});
    let reply = client.call("jobtools.call", params).await?;
    let text = reply["text"].as_str().unwrap_or_default();
    Ok(serde_json::from_str(text).unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_child_is_a_fresh_session_of_its_parent_and_is_never_remembered() {
    let mut h = Harness::new().await;
    h.engine
        .enable_job_tools(
            h.folder.path().join("endpoints"),
            PathBuf::from("yukioshi-agentd"),
            Limits::default(),
        )
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let mut parent = h.agent().await;
    parent.told().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&parent);

    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let child = h.agent().await;
    assert_eq!(child.spec.resume, None, "a child opens a fresh session");
    let plan = child.spec.job_tools.clone().expect("a child is handed its job tools");
    assert!(plan.child && plan.secret != secret, "the child has its own secret and is a child");
    let parent_plan = parent.spec.job_tools.clone().expect("the parent has its job tools");
    assert!(!parent_plan.child && parent_plan.secret == secret);

    let info = h.get(&child_id).await;
    assert_eq!(info.parent.as_deref(), Some(root.id.as_str()));
    assert_ne!(info.native_session_id, parent.spec.resume, "not the parent's session");
    child.turn_end(Outcome::Done, None).await;
    h.until(&child_id, JobState::Idle).await;

    let remembered =
        h.call("session.list", json!({"agent": "claude", "folder": h.folder.path()})).await;
    let text = remembered.unwrap().to_string();
    assert!(!text.contains(&child_id), "a child never becomes the remembered session: {text}");
}

#[tokio::test]
async fn parent_and_child_in_one_project_get_their_own_folders_never_the_project() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let project = h.folder.path().to_path_buf();
    let root = job_with_tools(&h, "parent task").await;
    let mut parent = h.agent().await;
    parent.told().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&parent);
    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let child = h.agent().await;

    let parent_plan = parent.spec.job_tools.clone().expect("the parent has its job tools");
    let child_plan = child.spec.job_tools.clone().expect("the child has its job tools");
    assert_eq!(parent_plan.folder, root_dir.join(&root.id), "the parent names its own folder");
    assert_eq!(child_plan.folder, root_dir.join(&child_id), "the child names its own folder");
    assert_ne!(parent_plan.folder, project, "the working folder is never the plan's folder");
    assert_ne!(child_plan.folder, project);
    assert!(parent_plan.folder.is_dir() && child_plan.folder.is_dir());
    assert_eq!(parent_plan.endpoint.parent(), Some(parent_plan.folder.as_path()));
    assert_eq!(child_plan.endpoint.parent(), Some(child_plan.folder.as_path()));

    h.call("job.stop", json!({"job": root.id})).await.unwrap();
    h.until(&child_id, JobState::Stopped).await;
    assert!(!parent_plan.folder.exists() && !child_plan.folder.exists(), "gone after the job ends");
}

#[tokio::test]
async fn ending_the_parent_ends_its_children_and_their_endpoints() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let _parent = h.agent().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&_parent);
    assert!(client::connect(&socket).await.is_ok(), "the endpoint is open while the job runs");

    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let _child = h.agent().await;
    h.until(&child_id, JobState::Working).await;

    h.call("job.stop", json!({"job": root.id})).await.unwrap();
    h.until(&child_id, JobState::Stopped).await;
    assert!(!root_dir.join(&root.id).exists(), "the endpoint folder is removed at the end");
    assert_eq!(h.engine.job_tools_secret(root.id.clone()).await.unwrap(), None);
}

#[tokio::test]
async fn a_restart_keeps_the_parent_and_stops_its_children() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let _parent = h.agent().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&_parent);
    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let _child = h.agent().await;
    h.until(&child_id, JobState::Working).await;

    let h = h.restart().await;
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    h.until(&child_id, JobState::Failed).await;
    assert!(h.get(&child_id).await.error.unwrap_or_default().contains("restarted"));
    let renewed = h.engine.job_tools_secret(root.id.clone()).await.unwrap();
    assert!(renewed.is_some(), "the parent gets its job tools back when it goes on");
}

#[tokio::test]
async fn a_child_question_names_the_child_and_its_parent_and_the_parent_hears_only_waiting() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let _parent = h.agent().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&_parent);
    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let child = h.agent().await;
    h.until(&child_id, JobState::Working).await;

    child.ask(&child_id, "rm -rf build").await;
    h.until(&child_id, JobState::Waiting).await;
    let question = |job: &str| {
        h.stored(job).iter().any(|event| event.to_string().contains("waits for your answer"))
    };
    assert!(question(&child_id), "the user is asked, with the child's own name");
    let asked = h.stored(&child_id).iter().any(|event| event.to_string().contains(&root.id));
    assert!(asked, "the question names the parent too");
    let parent_text: String = h.stored(&root.id).iter().map(Value::to_string).collect();
    assert!(parent_text.contains(&child_id) && parent_text.contains("Waiting"));
    assert!(!parent_text.contains("rm -rf build"), "the parent does not see the question itself");
}

#[tokio::test]
async fn two_levels_of_children_end_with_the_user_job_and_a_third_level_is_refused() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let root = job_with_tools(&h, "user task").await;
    let _root_agent = h.agent().await;
    let root_secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let started = tool(
        &socket_of(&_root_agent),
        &root_secret,
        "job_start",
        json!({"agent": "claude", "task": "child"}),
    )
    .await
    .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let child = h.agent().await;
    let child_secret = child.spec.job_tools.clone().unwrap().secret;
    let started = tool(
        &socket_of(&child),
        &child_secret,
        "job_start",
        json!({"agent": "claude", "task": "grandchild"}),
    )
    .await
    .unwrap();
    let grandchild_id = started["id"].as_str().unwrap().to_owned();
    let grandchild = h.agent().await;
    h.until(&grandchild_id, JobState::Working).await;
    assert_eq!(h.get(&grandchild_id).await.parent.as_deref(), Some(child_id.as_str()));

    let grandchild_secret = grandchild.spec.job_tools.clone().unwrap().secret;
    let refused = tool(
        &socket_of(&grandchild),
        &grandchild_secret,
        "job_start",
        json!({"agent": "claude", "task": "too deep"}),
    )
    .await;
    assert!(refused.is_err(), "a third level is refused by the limits");

    h.call("job.stop", json!({"job": root.id})).await.unwrap();
    h.until(&grandchild_id, JobState::Stopped).await;
    h.until(&child_id, JobState::Stopped).await;
}

#[tokio::test]
async fn a_stopped_root_with_job_tools_resumes_with_its_tools() {
    let mut h = Harness::new().await;
    h.engine
        .enable_job_tools(
            h.folder.path().join("endpoints"),
            PathBuf::from("yukioshi-agentd"),
            Limits::default(),
        )
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let mut agent = h.agent().await;
    agent.told().await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&root.id, JobState::Idle).await;
    h.call("job.stop", json!({"job": root.id})).await.unwrap();
    agent.closed().await;

    h.call("job.resume", json!({"job": root.id})).await.unwrap();
    let _resumed = h.agent().await;
    h.until(&root.id, JobState::Working).await;
    assert!(h.engine.job_tools_secret(root.id.clone()).await.unwrap().is_some());
}

#[tokio::test]
async fn a_note_to_a_parent_is_a_turn_the_turn_limit_counts() {
    let mut h = Harness::new().await;
    h.engine
        .enable_job_tools(
            h.folder.path().join("endpoints"),
            PathBuf::from("yukioshi-agentd"),
            Limits::default(),
        )
        .await
        .unwrap();
    let mut spec = h.spec("parent task");
    spec["job_tools"] = json!(true);
    spec["limits"] = json!({"turns": 2});
    let root = h.job("job.start", spec).await;
    let mut parent = h.agent().await;
    parent.told().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&parent);
    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let mut child = h.agent().await;
    child.told().await;
    child.turn_end(Outcome::Done, None).await;
    h.until(&child_id, JobState::Idle).await;

    // The note goes into the parent's running turn as a turn of its own, queued after it.
    let note = parent.said().await;
    assert!(matches!(&note, Said::Send(text, SendMode::Queue) if text.contains("data for you")));
    parent.turn_end(Outcome::Done, None).await;
    h.until(&root.id, JobState::Idle).await;

    // The parent's first turn and the note's turn use up the two turns: no third one is taken.
    let error = h.call("job.send", json!({"job": root.id, "text": "more"})).await.unwrap_err();
    assert_eq!(error.code, RpcError::WRONG_STATE);
}

/// A job that may use the job tools and is resumed by a restart waits until the tools are on. The
/// usage check that a restart starts answers within moments; the job must not start without tools
/// when it does, while the tools are still being switched on.
#[tokio::test]
async fn a_restarted_job_waits_until_its_job_tools_are_on() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let _parent = h.agent().await;

    let mut h = h.restart().await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let job = h.get(&root.id).await;
    assert_ne!(job.state, JobState::Failed, "{:?}", job.error);

    h.engine
        .enable_job_tools(root_dir, PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let _parent = h.agent().await;
}

#[tokio::test]
async fn a_follow_up_to_a_child_that_waits_for_the_user_is_refused_and_not_queued() {
    let mut h = Harness::new().await;
    let root_dir = h.folder.path().join("endpoints");
    h.engine
        .enable_job_tools(root_dir.clone(), PathBuf::from("yukioshi-agentd"), Limits::default())
        .await
        .unwrap();
    let root = job_with_tools(&h, "parent task").await;
    let _parent = h.agent().await;
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&_parent);
    let started = tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"}))
        .await
        .unwrap();
    let child_id = started["id"].as_str().unwrap().to_owned();
    let child = h.agent().await;
    h.until(&child_id, JobState::Working).await;
    child.ask(&child_id, "rm -rf build").await;
    h.until(&child_id, JobState::Waiting).await;

    let refused = tool(&socket, &secret, "job_send", json!({"id": child_id, "message": "go on"}))
        .await
        .unwrap_err();
    assert!(refused.contains("waits for an answer from the user"), "{refused}");
    assert_eq!(h.get(&child_id).await.state, JobState::Waiting);
}

/// A child gets the isolation of its parent, even though its own request asks for none: a Docker
/// parent never has a child that runs less isolated.
#[tokio::test]
async fn a_child_is_never_less_isolated_than_its_docker_parent() {
    let mut h = Harness::new().await;
    h.engine
        .enable_job_tools(
            h.folder.path().join("endpoints"),
            PathBuf::from("yukioshi-agentd"),
            Limits::default(),
        )
        .await
        .unwrap();
    let mut spec = h.spec("parent task");
    spec["job_tools"] = json!(true);
    spec["isolation"] = json!("docker");
    let root = h.job("job.start", spec).await;
    let mut parent = h.agent().await;
    parent.told().await;
    assert_eq!(parent.spec.isolation, Isolation::Docker);
    let secret = h.engine.job_tools_secret(root.id.clone()).await.unwrap().unwrap();
    let socket = socket_of(&parent);

    tool(&socket, &secret, "job_start", json!({"agent": "claude", "task": "child"})).await.unwrap();
    let child = h.agent().await;
    assert_eq!(child.spec.isolation, Isolation::Docker, "the child keeps the parent's isolation");
}
