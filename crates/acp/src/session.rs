//! One session of the agent. Its messages wait in a queue and run one turn at a time. A session
//! that lost its process is opened again on the next turn, with `session/load` when the agent
//! can restore sessions.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use yukioshi_agent_protocol::{
    AdapterEvent, AgentError, Answer, EventBody, Level, Outcome, ProjectRoot, SendMode, Session,
    SessionSpec, Tokens, TurnEnd, project_root,
};

use crate::{
    host::Host,
    rpc::{Process, Route, to_agent_error},
    wire,
};

const TURN_QUEUE: usize = 16;
/// Said when a job is refused because the mode that asks cannot be set. It completes "this agent
/// does not support ...".
const NO_ASK_MODE: &str = "asking before each command, file change and network access: the agent \
    does not offer the mode that asks, so it cannot be made to ask";
const MODE_NOT_CONFIRMED: &str = "asking before each command, file change and network access: the \
    agent did not confirm the mode that asks";
const CALL_LIMIT: Duration = Duration::from_secs(60);
const CLOSE_GRACE_DEFAULT: Duration = Duration::from_secs(5);

/// What the turn driver and the session handle share.
pub(crate) struct Core {
    host: Arc<Host>,
    policy: yukioshi_agent_protocol::Policy,
    model: Option<String>,
    cwd: PathBuf,
    project: ProjectRoot,
    events: mpsc::Sender<AdapterEvent>,
    native: StdMutex<Option<String>>,
    /// What the turns of this session used so far, reported as a running total.
    used: StdMutex<Tokens>,
    /// The process the session is bound to, and its route.
    bound: Mutex<Option<Arc<Process>>>,
    closed: AtomicBool,
}

pub(crate) struct AcpSession {
    core: Arc<Core>,
    turns: StdMutex<Option<mpsc::Sender<String>>>,
    driver: StdMutex<Option<JoinHandle<()>>>,
}

/// Opens a session: starts or reuses the process, then creates or restores the session.
pub(crate) async fn open(
    host: Arc<Host>,
    spec: SessionSpec,
    events: mpsc::Sender<AdapterEvent>,
) -> Result<Box<dyn Session>, AgentError> {
    let cwd = std::fs::canonicalize(&spec.cwd)?;
    let project = project_root(&cwd);
    let core = Arc::new(Core {
        host,
        policy: spec.policy,
        model: spec.model,
        cwd,
        project,
        events,
        native: StdMutex::new(spec.resume),
        used: StdMutex::new(Tokens::default()),
        bound: Mutex::new(None),
        closed: AtomicBool::new(false),
    });
    core.attach().await?;
    let (turns, queue) = mpsc::channel(TURN_QUEUE);
    let driver = tokio::spawn(drive(core.clone(), queue));
    Ok(Box::new(AcpSession {
        core,
        turns: StdMutex::new(Some(turns)),
        driver: StdMutex::new(Some(driver)),
    }))
}

async fn drive(core: Arc<Core>, mut queue: mpsc::Receiver<String>) {
    while let Some(text) = queue.recv().await {
        if core.closed.load(Ordering::SeqCst) {
            break;
        }
        let end = core.run_turn(&text).await;
        core.emit(EventBody::TurnEnd(end)).await;
    }
}

impl Core {
    fn native_id(&self) -> Option<String> {
        self.native.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    async fn emit(&self, body: EventBody) {
        let _ = self.events.send(AdapterEvent::from(body)).await;
    }

    async fn current(&self) -> Option<Arc<Process>> {
        self.bound.lock().await.clone()
    }

    /// Binds the session to a live process, opening it there when the process is new to it.
    async fn attach(&self) -> Result<Arc<Process>, AgentError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(AgentError::Exited("the session is closed".into()));
        }
        let process = self.host.process(&self.cwd).await?;
        let mut bound = self.bound.lock().await;
        if bound.as_ref().is_some_and(|known| Arc::ptr_eq(known, &process)) {
            return Ok(process);
        }
        self.open_on(&process).await?;
        *bound = Some(process.clone());
        Ok(process)
    }

    async fn open_on(&self, process: &Arc<Process>) -> Result<(), AgentError> {
        let route = || {
            Route::new(
                self.events.clone(),
                self.policy.clone(),
                self.cwd.clone(),
                self.project.clone(),
            )
        };
        let (id, config) = match self.native_id() {
            None => {
                let params = json!({ "cwd": self.cwd, "mcpServers": [] });
                let value = process
                    .call_creating("session/new", params, route())
                    .await
                    .map_err(|err| to_agent_error(err, "starting a session"))?;
                let id = session_id_of(&value)?;
                *self.native.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(id.clone());
                (id, value)
            }
            Some(id) => {
                let value = self.restore(process, &id, route).await?;
                (id, value)
            }
        };
        if let Some(mode) = self.host.ask_mode() {
            let options = config.get("configOptions").unwrap_or(&Value::Null);
            self.ask_before_acting(process, &id, options, mode).await?;
        }
        process.set_models(wire::models_from_config(
            config.get("configOptions").unwrap_or(&Value::Null),
        ));
        if let Some(model) = &self.model {
            let params = json!({ "sessionId": id, "configId": "model", "value": model });
            process
                .call("session/set_config_option", params, Some(CALL_LIMIT))
                .await
                .map_err(|err| to_agent_error(err, "choosing the model"))?;
        }
        let model = self
            .model
            .clone()
            .or_else(|| wire::current_model(config.get("configOptions").unwrap_or(&Value::Null)));
        self.emit(EventBody::Started { native_session_id: Some(id), model }).await;
        Ok(())
    }

    /// Sets the `mode` option to the value that makes the agent ask. The session must offer the
    /// value, and the answer must show it as current. Otherwise the job fails, because nothing else
    /// keeps the agent from acting.
    async fn ask_before_acting(
        &self,
        process: &Arc<Process>,
        id: &str,
        options: &Value,
        mode: &str,
    ) -> Result<(), AgentError> {
        if !wire::offers_value(options, "mode", mode) {
            return Err(AgentError::Unsupported(NO_ASK_MODE));
        }
        let params = json!({ "sessionId": id, "configId": "mode", "value": mode });
        let answer = process
            .call("session/set_config_option", params, Some(CALL_LIMIT))
            .await
            .map_err(|err| to_agent_error(err, "choosing the mode"))?;
        let shown =
            wire::current_value(answer.get("configOptions").unwrap_or(&Value::Null), "mode");
        if shown.as_deref() != Some(mode) {
            return Err(AgentError::Unsupported(MODE_NOT_CONFIRMED));
        }
        Ok(())
    }

    /// Restores a session in a process that did not create it. Needs `session/load` or `session/resume`.
    async fn restore(
        &self,
        process: &Arc<Process>,
        id: &str,
        route: impl Fn() -> Route,
    ) -> Result<Value, AgentError> {
        let (method, params) = if process.caps.load {
            ("session/load", json!({ "sessionId": id, "cwd": self.cwd, "mcpServers": [] }))
        } else if process.caps.resume {
            ("session/resume", json!({ "sessionId": id, "cwd": self.cwd, "mcpServers": [] }))
        } else {
            return Err(AgentError::Unsupported("resume"));
        };
        process.add_route(id, route());
        match process.call(method, params, Some(CALL_LIMIT)).await {
            Ok(value) => Ok(value),
            Err(err) => {
                process.remove_route(id);
                Err(to_agent_error(err, "restoring the session"))
            }
        }
    }

    async fn run_turn(&self, text: &str) -> TurnEnd {
        let process = match self.attach().await {
            Ok(process) => process,
            Err(err) => return failed(&err.to_string()),
        };
        let Some(id) = self.native_id() else {
            return failed("the session has no id");
        };
        // Text that came before this turn, such as a replayed history, is not part of its reply.
        process.finish_reply(&id);
        let params = json!({ "sessionId": id, "prompt": [{ "type": "text", "text": text }] });
        let answer = process.call("session/prompt", params, None).await;
        self.send_reply(&process, &id).await;
        match answer {
            Ok(result) => {
                self.count_usage(&result).await;
                turn_end_of(result.get("stopReason").and_then(Value::as_str))
            }
            Err(err) => turn_error(&to_agent_error(err, "the turn").to_string()),
        }
    }

    /// Sends the turn's text as one complete message, which is what the job's result shows.
    async fn send_reply(&self, process: &Process, id: &str) {
        let (text, cut) = process.finish_reply(id);
        if cut {
            note(&self.events, "the reply is longer than 1 MiB, so the end of it is not kept")
                .await;
        }
        if !text.is_empty() {
            self.emit(EventBody::Message { text }).await;
        }
    }

    /// Adds what the turn used to the session's total. An answer without counts adds nothing.
    async fn count_usage(&self, result: &Value) {
        let Some(turn) = turn_usage(result) else {
            return;
        };
        let total = {
            let mut used = self.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            *used = *used + turn;
            *used
        };
        self.emit(EventBody::Tokens(total)).await;
    }

    /// Lets go of the process: the open request is answered as cancelled, and the route is removed.
    async fn detach(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let Some(process) = self.bound.lock().await.take() else {
            return;
        };
        if let Some(id) = self.native_id() {
            process.interrupt(&id).await;
            process.remove_route(&id);
        }
    }
}

fn session_id_of(value: &Value) -> Result<String, AgentError> {
    value
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AgentError::Protocol("the agent created a session without an id".into()))
}

/// The input and output counts of a prompt answer. ACP gives no cost, and the cache counts are not
/// read, so those stay at zero.
fn turn_usage(result: &Value) -> Option<Tokens> {
    let usage = result.get("usage")?;
    Some(Tokens {
        input: usage.get("inputTokens")?.as_u64()?,
        output: usage.get("outputTokens")?.as_u64()?,
        ..Tokens::default()
    })
}

fn turn_end_of(stop: Option<&str>) -> TurnEnd {
    match stop {
        Some("end_turn") => {
            TurnEnd { outcome: Outcome::Done, structured: None, error: None, resets_at: None }
        }
        Some("cancelled") => TurnEnd {
            outcome: Outcome::Interrupted,
            structured: None,
            error: None,
            resets_at: None,
        },
        Some("refusal") => failed("the agent refused the request"),
        Some("max_tokens") => failed("the reply reached the token limit"),
        Some("max_turn_requests") => failed("the turn used too many model requests"),
        other => failed(&format!(
            "the agent ended the turn for an unknown reason: {}",
            other.unwrap_or("none")
        )),
    }
}

/// A failed turn. A message about a usage limit becomes a limit, so the job can wait for the reset.
fn turn_error(message: &str) -> TurnEnd {
    let lower = message.to_lowercase();
    if lower.contains("limit") || lower.contains("quota") {
        return TurnEnd {
            outcome: Outcome::Limit,
            structured: None,
            error: Some(message.to_string()),
            resets_at: None,
        };
    }
    failed(message)
}

fn failed(message: &str) -> TurnEnd {
    TurnEnd {
        outcome: Outcome::Failed,
        structured: None,
        error: Some(message.to_string()),
        resets_at: None,
    }
}

#[async_trait]
impl Session for AcpSession {
    fn native_session_id(&self) -> Option<String> {
        self.core.native_id()
    }

    /// ACP has no steering that the backend can rely on, so every message waits for the running
    /// turn to end, whatever the mode.
    async fn send(&self, text: &str, _mode: SendMode) -> Result<(), AgentError> {
        let sender = self.turns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let Some(sender) = sender else {
            return Err(AgentError::Exited("the session is closed".into()));
        };
        sender.try_send(text.to_string()).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => {
                AgentError::Protocol("too many messages wait for the running turn".into())
            }
            mpsc::error::TrySendError::Closed(_) => {
                AgentError::Exited("the session is closed".into())
            }
        })
    }

    async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), AgentError> {
        let process = self
            .core
            .current()
            .await
            .ok_or_else(|| AgentError::Protocol("no agent process is running".into()))?;
        let id = self
            .core
            .native_id()
            .ok_or_else(|| AgentError::Protocol("the session has no id".into()))?;
        process.answer(&id, request_id, &answer).await
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        if let (Some(process), Some(id)) = (self.core.current().await, self.core.native_id()) {
            process.interrupt(&id).await;
        }
        Ok(())
    }

    async fn close(&self, grace: Duration) -> Result<(), AgentError> {
        self.turns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        self.core.detach().await;
        let driver = self.driver.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        if let Some(driver) = driver {
            let limit = if grace.is_zero() { CLOSE_GRACE_DEFAULT } else { grace };
            let _ = tokio::time::timeout(limit, driver).await;
        }
        Ok(())
    }
}

impl Drop for AcpSession {
    fn drop(&mut self) {
        self.turns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let core = self.core.clone();
            handle.spawn(async move { core.detach().await });
        }
    }
}

/// Notices about options the agent cannot use, shown to the user with the session's events.
pub(crate) async fn note(events: &mpsc::Sender<AdapterEvent>, text: &str) {
    let _ = events
        .send(AdapterEvent::from(EventBody::Notice {
            level: Level::Warning,
            text: text.to_string(),
        }))
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_reasons_map_to_outcomes() {
        assert_eq!(turn_end_of(Some("end_turn")).outcome, Outcome::Done);
        assert_eq!(turn_end_of(Some("cancelled")).outcome, Outcome::Interrupted);
        assert_eq!(turn_end_of(Some("refusal")).outcome, Outcome::Failed);
        assert_eq!(turn_end_of(Some("something_new")).outcome, Outcome::Failed);
    }

    #[test]
    fn a_usage_limit_message_is_a_limit_and_other_failures_are_not() {
        assert_eq!(turn_error("the usage limit is reached").outcome, Outcome::Limit);
        assert_eq!(turn_error("quota exhausted").outcome, Outcome::Limit);
        assert_eq!(turn_error("the connection broke").outcome, Outcome::Failed);
    }
}
