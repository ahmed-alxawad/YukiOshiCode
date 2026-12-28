//! The safety settings: what `hello` reports, who may change them, and what a change does to the
//! jobs that are queued, running or idle.

mod support;

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use serde_json::{Value, json};
use support::*;
use yukioshi_agent_protocol::*;

/// Keeps the settings as the test sets them, and gives the job limit to the engine like the backend does.
struct Control {
    settings: Mutex<Safety>,
    limit: Arc<AtomicUsize>,
    keep_running: bool,
}

impl SafetyControl for Control {
    fn current(&self) -> Safety {
        self.settings.lock().unwrap().clone()
    }

    fn keep_running(&self) -> bool {
        self.keep_running
    }

    fn apply(&self, next: &Safety) -> Result<bool, String> {
        let mut now = self.settings.lock().unwrap();
        let stricter = next.is_stricter_than(&now);
        self.limit.store(next.max_running, Ordering::SeqCst);
        let revision = now.revision.map(|revision| revision + 1);
        *now = Safety { revision, ..next.clone() };
        Ok(stricter)
    }
}

fn safety(max_running: usize) -> Safety {
    Safety {
        require_agent_sandbox: false,
        agent_sandbox: Switch::On,
        allow_hosts: vec!["cdn.example.com".into()],
        env_keep: BTreeMap::from([(AgentKind::Claude, vec!["AWS_PROFILE".into()])]),
        programs: BTreeMap::new(),
        max_running,
        revision: Some(1),
    }
}

fn install(h: &Harness, settings: Safety) -> Arc<Control> {
    let control = Arc::new(Control {
        settings: Mutex::new(settings),
        limit: h.engine.job_limit(),
        keep_running: false,
    });
    h.engine.set_safety(control.clone()).expect("set once");
    control
}

fn as_value(settings: &Safety) -> Value {
    serde_json::to_value(settings).unwrap()
}

/// The settings as a client sends them after reading `hello`: with the revision it read.
fn change(h: &Harness, settings: &Safety) -> Value {
    let mut value = as_value(settings);
    value["revision"] = h.engine.hello_extras()["revision"].clone();
    value
}

#[tokio::test]
async fn hello_tells_the_settings_as_plain_values_and_only_the_names_of_kept_variables() {
    let h = Harness::new().await;
    let before = h.engine.hello_extras();
    assert!(!before.contains_key("agent_sandbox"), "no settings are reported until they are given");
    assert_eq!(before["queue_paused"], false, "the queue state is always reported");
    install(&h, safety(3));
    let facts = h.engine.hello_extras();
    assert_eq!(facts["agent_sandbox"], "on");
    assert_eq!(facts["allow_hosts"], json!(["cdn.example.com"]));
    assert_eq!(facts["env_keep"], json!({"claude": ["AWS_PROFILE"]}));
    assert_eq!(facts["programs"], json!({}));
    assert_eq!(facts["max_running"], 3);
    assert_eq!(facts["keep_running"], false);
    assert_eq!(facts["revision"], 1);
}

#[tokio::test]
async fn an_agent_child_cannot_change_the_settings_and_nothing_changes() {
    let h = Harness::new().await;
    let control = install(&h, safety(8));
    let before = control.current();
    let child = Peer { pid: Some(1), is_agent_child: true };
    let mut loosened = safety(8);
    loosened.agent_sandbox = Switch::Off;
    let error = h.call_as(child, "settings.apply", change(&h, &loosened)).await.unwrap_err();
    assert_eq!(error.code, RpcError::NOT_ALLOWED);
    assert_eq!(control.current(), before, "a refused change changes nothing");
}

#[tokio::test]
async fn without_settings_in_the_backend_a_change_is_refused() {
    let h = Harness::new().await;
    let error = h.call("settings.apply", as_value(&safety(8))).await.unwrap_err();
    assert_eq!(error.code, RpcError::NOT_ALLOWED);
}

/// The new job limit counts from the next start: the second job waits for the new limit of one.
#[tokio::test]
async fn a_new_job_gets_the_new_limit() {
    let mut h = Harness::new().await;
    install(&h, safety(8));
    h.report_quota(100.0, None);
    h.call("settings.apply", change(&h, &safety(1))).await.unwrap();
    let mut jobs = Vec::new();
    for number in 0..2 {
        let mut spec = h.spec(&format!("task {number}"));
        spec["session"] = json!("fresh");
        jobs.push(h.job("job.start", spec).await);
    }
    let _first = h.agent().await;
    assert!(h.no_session_within(std::time::Duration::from_millis(300)).await);
    assert_eq!(h.get(&jobs[1].id).await.state, JobState::Queued);
}

/// A stricter setting stops a running turn; the session reopens under the settings in force and the
/// turn's text goes on, as a stricter policy does.
#[tokio::test]
async fn a_stricter_setting_stops_the_running_turn_and_the_session_reopens() {
    let mut h = Harness::new().await;
    install(&h, safety(8));
    let spec = h.spec("start");
    let (_job, mut agent) = h.working(spec).await;
    let mut stricter = safety(8);
    stricter.allow_hosts.clear();
    h.call("settings.apply", change(&h, &stricter)).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));
    agent.turn_end(Outcome::Interrupted, None).await;
    assert!(matches!(agent.said().await, Said::Close));
    let mut reopened = h.agent().await;
    let told = reopened.told().await;
    assert!(told.contains("safety settings"), "{told}");
}

/// A looser setting does not touch the running turn: the same session takes the next message.
#[tokio::test]
async fn a_looser_setting_leaves_the_running_turn_alone() {
    let mut h = Harness::new().await;
    install(&h, safety(8));
    let spec = h.spec("start");
    let (job, mut agent) = h.working(spec).await;
    let mut looser = safety(2);
    looser.agent_sandbox = Switch::Off;
    looser.allow_hosts.push("new.example.net".into());
    looser.env_keep.insert(AgentKind::Codex, vec!["OPENAI_ORG".into()]);
    h.call("settings.apply", change(&h, &looser)).await.unwrap();
    assert_eq!(h.get(&job.id).await.state, JobState::Working);
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    h.call("job.send", json!({"job": job.id, "text": "more"})).await.unwrap();
    assert_eq!(agent.told().await, "more", "the same session takes the message");
    assert!(h.no_session_within(std::time::Duration::from_millis(300)).await);
}

/// An idle session is closed by a stricter setting; the next message opens a new one under it.
#[tokio::test]
async fn a_stricter_setting_closes_an_idle_session_and_the_next_message_opens_a_new_one() {
    let mut h = Harness::new().await;
    install(&h, safety(8));
    let spec = h.spec("start");
    let (job, mut agent) = h.working(spec).await;
    agent.turn_end(Outcome::Done, None).await;
    h.until(&job.id, JobState::Idle).await;
    let mut stricter = safety(8);
    stricter.env_keep.clear();
    h.call("settings.apply", change(&h, &stricter)).await.unwrap();
    agent.closed().await;
    h.call("job.send", json!({"job": job.id, "text": "next"})).await.unwrap();
    let mut reopened = h.agent().await;
    assert!(reopened.told().await.contains("next"));
}

/// A raised job limit starts the jobs that wait for it at once, without the next queue tick.
#[tokio::test]
async fn a_raised_limit_starts_the_waiting_jobs_at_once() {
    let mut h = Harness::new().await;
    install(&h, safety(8));
    h.call("settings.apply", change(&h, &safety(1))).await.unwrap();
    h.report_quota(100.0, None);
    for number in 0..2 {
        let mut spec = h.spec(&format!("task {number}"));
        spec["session"] = json!("fresh");
        h.job("job.start", spec).await;
    }
    let _first = h.agent().await;
    assert!(h.no_session_within(std::time::Duration::from_millis(300)).await);
    h.call("settings.apply", change(&h, &safety(2))).await.unwrap();
    let _second = h.agent().await;
}

/// A second stricter change while the turn is being interrupted sends no second Interrupt and
/// holds no second settings note: the session reopens once, with one note.
#[tokio::test]
async fn a_second_stricter_change_does_not_interrupt_or_note_again() {
    let mut h = Harness::new().await;
    install(&h, safety(8));
    let spec = h.spec("start");
    let (_job, mut agent) = h.working(spec).await;
    let mut stricter = safety(8);
    stricter.allow_hosts.clear();
    h.call("settings.apply", change(&h, &stricter)).await.unwrap();
    assert!(matches!(agent.said().await, Said::Interrupt));
    stricter.env_keep.clear();
    h.call("settings.apply", change(&h, &stricter)).await.unwrap();
    let again = tokio::time::timeout(std::time::Duration::from_millis(300), agent.said()).await;
    assert!(again.is_err(), "a second Interrupt was sent");
    agent.turn_end(Outcome::Interrupted, None).await;
    assert!(matches!(agent.said().await, Said::Close));
    let mut reopened = h.agent().await;
    let told = reopened.told().await;
    assert_eq!(told.matches("safety settings").count(), 1, "{told}");
}

#[tokio::test]
async fn a_stale_revision_is_refused_with_the_present_settings_and_nothing_changes() {
    let h = Harness::new().await;
    let control = install(&h, safety(8));
    let read = change(&h, &safety(8));
    h.call("settings.apply", change(&h, &safety(4))).await.unwrap();
    let before = control.current();
    let mut loosened = safety(4);
    loosened.agent_sandbox = Switch::Off;
    let mut stale = as_value(&loosened);
    stale["revision"] = read["revision"].clone();
    let error = h.call("settings.apply", stale).await.unwrap_err();
    assert_eq!(error.code, RpcError::REVISION_STALE);
    let data = error.data.expect("the present settings are sent back");
    assert_eq!(data["revision"], 2);
    assert_eq!(data["settings"]["max_running"], 4);
    assert_eq!(control.current(), before, "a refused change changes nothing");
}

#[tokio::test]
async fn a_missing_revision_is_refused_and_nothing_changes() {
    let h = Harness::new().await;
    let control = install(&h, safety(8));
    let before = control.current();
    let mut missing = as_value(&safety(2));
    missing.as_object_mut().expect("object").remove("revision");
    let error = h.call("settings.apply", missing).await.unwrap_err();
    assert_eq!(error.code, RpcError::REVISION_STALE);
    assert_eq!(control.current(), before, "a change without a revision changes nothing");
}

#[tokio::test]
async fn an_accepted_change_raises_the_revision() {
    let h = Harness::new().await;
    install(&h, safety(8));
    let reply = h.call("settings.apply", change(&h, &safety(3))).await.unwrap();
    assert_eq!(reply["revision"], 2);
    assert_eq!(h.engine.hello_extras()["revision"], 2);
}

#[tokio::test]
async fn a_second_client_watching_hears_an_accepted_change() {
    let h = Harness::new().await;
    install(&h, safety(8));
    let Reply::Stream(first, mut changes) =
        soon(h.engine.call(&Peer::default(), "settings.watch", json!({}))).await.unwrap()
    else {
        panic!("settings.watch answers as a stream");
    };
    assert_eq!(first["revision"], 1);
    h.call("settings.apply", change(&h, &safety(3))).await.unwrap();
    let heard = soon(changes.recv()).await.expect("the change is sent to the watcher");
    assert_eq!(heard["revision"], 2);
    assert_eq!(heard["settings"]["max_running"], 3);
}

#[tokio::test]
async fn a_watcher_that_falls_behind_is_told_to_read_again_and_keeps_watching() {
    let h = Harness::new().await;
    install(&h, safety(8));
    let Reply::Stream(_first, mut changes) =
        soon(h.engine.call(&Peer::default(), "settings.watch", json!({}))).await.unwrap()
    else {
        panic!("settings.watch answers as a stream");
    };
    // More changes than the watch can hold, none of them read yet.
    for n in 0..150 {
        h.call("settings.apply", change(&h, &safety(2 + n % 6))).await.unwrap();
    }
    let mut seen = 0;
    loop {
        let event = soon(changes.recv()).await.expect("the watch stays open after falling behind");
        if event["read_again"] == true {
            break;
        }
        seen += 1;
        assert!(seen <= 150, "no read-again event after a lag");
    }
    // The changes still waiting in the watch come first; the newest one must still arrive.
    let latest =
        h.call("settings.apply", change(&h, &safety(3))).await.unwrap()["revision"].clone();
    for _ in 0..200 {
        let heard = soon(changes.recv()).await.expect("the watch keeps watching");
        if heard["revision"] == latest {
            assert_eq!(heard["settings"]["max_running"], 3);
            return;
        }
    }
    panic!("the newest change never arrived after the lag");
}

#[tokio::test]
async fn the_record_says_when_only_the_outer_sandbox_protects_a_job() {
    let mut h = Harness::new().await;
    let (job, agent) = h.working(h.spec("work")).await;
    assert!(!h.get(&job.id).await.only_outer_sandbox);
    let text = yukioshi_agent_protocol::ONLY_OUTER_NOTE.to_string();
    let level = yukioshi_agent_protocol::Level::Warning;
    agent.emit(yukioshi_agent_protocol::EventBody::Notice { level, text }).await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !h.get(&job.id).await.only_outer_sandbox {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the job's record says it");
}

#[test]
fn demanding_both_sandboxes_is_stricter() {
    let before = safety(1);
    let both = yukioshi_agent_protocol::Safety { require_agent_sandbox: true, ..before.clone() };
    assert!(both.is_stricter_than(&before));
    assert!(!before.is_stricter_than(&both));
}
