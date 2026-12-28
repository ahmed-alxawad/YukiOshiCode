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
use yukioshi_agent_jobtools::{handover, secret::Secret};
use yukioshi_agent_protocol::{
    AdapterEvent, AgentError, Answer, EventBody, JobToolsPlan, Level, Outcome, SandboxPlan,
    SendMode, Session, SessionSpec, Tokens, TurnEnd,
};

use crate::{
    host::Host,
    map,
    rpc::{CallError, Process, Route, SESSION_NOT_FOUND, to_agent_error},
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
    model: Option<String>,
    cwd: PathBuf,
    /// The sandbox of the job; its process is never shared with another plan.
    plan: SandboxPlan,
    /// The MCP servers the session is created with: the job tools, or none.
    mcp_servers: Value,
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

/// The MCP servers of a session: the job tools of its job, or none. The secret travels over the
/// agent's connection only, not in its environment.
fn mcp_servers(plan: Option<&JobToolsPlan>) -> Value {
    match plan {
        Some(plan) => handover::acp_servers(
            &plan.program.to_string_lossy(),
            &plan.endpoint.to_string_lossy(),
            &Secret::new(plan.secret.clone()),
        ),
        None => json!([]),
    }
}

/// Opens a session: starts or reuses the process, then creates or restores the session. A `notice`
/// is sent right after the session has started, before the program can send anything.
pub(crate) async fn open(
    host: Arc<Host>,
    spec: SessionSpec,
    events: mpsc::Sender<AdapterEvent>,
    notice: Option<&str>,
) -> Result<Box<dyn Session>, AgentError> {
    let cwd = std::fs::canonicalize(&spec.cwd)?;
    let mcp_servers = mcp_servers(spec.job_tools.as_ref());
    let plan =
        SandboxPlan::of_job(host.kind(), &spec.policy, spec.job_tools.as_ref(), spec.isolation);
    let core = Arc::new(Core {
        host,
        model: spec.model,
        cwd,
        plan,
        mcp_servers,
        events,
        native: StdMutex::new(spec.resume),
        used: StdMutex::new(Tokens::default()),
        bound: Mutex::new(None),
        closed: AtomicBool::new(false),
    });
    core.attach().await?;
    if let Some(text) = notice {
        note(&core.events, text).await;
    }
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
        // A turn that the agent's exit ended has no end of its own: the exit closes it.
        if let Some(end) = core.run_turn(&text).await {
            core.emit(EventBody::TurnEnd(end)).await;
        }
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
        let process = self.host.process(&self.cwd, &self.plan).await?;
        let mut bound = self.bound.lock().await;
        if bound.as_ref().is_some_and(|known| Arc::ptr_eq(known, &process)) {
            return Ok(process);
        }
        self.open_on(&process).await?;
        *bound = Some(process.clone());
        Ok(process)
    }

    async fn open_on(&self, process: &Arc<Process>) -> Result<(), AgentError> {
        let route = || Route::new(self.events.clone(), self.cwd.clone()).watched(self.host.asks());
        let (id, config) = match self.native_id() {
            None => {
                let params = json!({ "cwd": self.cwd, "mcpServers": self.mcp_servers });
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
        // The session is not bound yet, so detaching would not remove its route. A refused setting
        // therefore removes the route here, or the agent's updates for it would still be routed.
        if let Err(err) = self.configure(process, &id, &config).await {
            process.remove_route(&id);
            return Err(err);
        }
        let model = self
            .model
            .clone()
            .or_else(|| wire::current_model(config.get("configOptions").unwrap_or(&Value::Null)));
        self.emit(EventBody::Started { native_session_id: Some(id), model }).await;
        Ok(())
    }

    /// Sets what the job asks for on a session that is open: the ask mode, then the model.
    async fn configure(
        &self,
        process: &Arc<Process>,
        id: &str,
        config: &Value,
    ) -> Result<(), AgentError> {
        if let Some(mode) = self.host.ask_mode() {
            let options = config.get("configOptions").unwrap_or(&Value::Null);
            self.ask_before_acting(process, id, options, mode).await?;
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
            (
                "session/load",
                json!({ "sessionId": id, "cwd": self.cwd, "mcpServers": self.mcp_servers }),
            )
        } else if process.caps.resume {
            (
                "session/resume",
                json!({ "sessionId": id, "cwd": self.cwd, "mcpServers": self.mcp_servers }),
            )
        } else {
            return Err(AgentError::Unsupported("resume"));
        };
        // A loaded history is replayed as updates. Its tool calls were judged when they ran, in an
        // earlier process, so they are not judged here: the watch starts when the replay ends.
        let replays = method == "session/load";
        process.add_route(id, route().watched(self.host.asks() && !replays).replaying(replays));
        match process.call(method, params, Some(CALL_LIMIT)).await {
            Ok(value) => {
                if replays {
                    process.end_replay(id);
                    process.watch(id, self.host.asks());
                }
                Ok(value)
            }
            Err(err) => {
                process.remove_route(id);
                Err(match err {
                    // The agent no longer keeps the session, so a job that continues it must not
                    // keep asking for it.
                    CallError::Rpc { code: SESSION_NOT_FOUND, .. } => {
                        AgentError::SessionGone(id.to_string())
                    }
                    other => to_agent_error(other, "restoring the session"),
                })
            }
        }
    }

    /// The end of the turn, or `None` when the agent exited during it: the exit is reported
    /// alone, and the engine restarts the job. A failed turn sent before the exit would end the
    /// job at once, without a restart.
    async fn run_turn(&self, text: &str) -> Option<TurnEnd> {
        let process = match self.attach().await {
            Ok(process) => process,
            Err(err) => return Some(failed(&err.to_string())),
        };
        let Some(id) = self.native_id() else {
            return Some(failed("the session has no id"));
        };
        // Text and usage that came before this turn, such as a replayed history, are not part of it.
        process.finish_turn(&id);
        let params = json!({ "sessionId": id, "prompt": [{ "type": "text", "text": text }] });
        let answer = process.call("session/prompt", params, None).await;
        let fallback_usage = self.send_reply(&process, &id).await;
        let result = answer.as_ref().ok();
        self.count_usage(result, fallback_usage).await;
        match answer {
            Ok(result) => Some(turn_end_of(result.get("stopReason").and_then(Value::as_str))),
            Err(CallError::Exited) if !process.is_alive() => None,
            Err(err) => Some(turn_error(&to_agent_error(err, "the turn").to_string())),
        }
    }

    /// Sends the turn's text as one complete message, which is what the job's result shows, and
    /// returns any turn usage captured from `usage_update`.
    async fn send_reply(&self, process: &Process, id: &str) -> Option<Tokens> {
        let (text, cut, usage) = process.finish_turn(id);
        if cut {
            note(&self.events, "the reply is longer than 1 MiB, so the end of it is not kept")
                .await;
        }
        if !text.is_empty() {
            self.emit(EventBody::Message { text }).await;
        }
        usage
    }

    /// Adds what the turn used to the session's total. Prefers the prompt answer's `usage` and
    /// falls back to `usage_update` counts when the answer has none.
    async fn count_usage(&self, result: Option<&Value>, fallback: Option<Tokens>) {
        let Some(turn) = result.and_then(turn_usage).or(fallback) else {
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

/// The token counts of a prompt answer. ACP gives no cost, so `cost_usd` stays `None`.
fn turn_usage(result: &Value) -> Option<Tokens> {
    map::tokens_from_usage(result.get("usage")?)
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
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use yukioshi_agent_protocol::{
        Access, Action, ChildControl, ChildIo, Effect, ExitInfo, Policy, PolicyRule, ProcessSpec,
        Spawner,
    };

    struct TestControl;

    #[async_trait]
    impl ChildControl for TestControl {
        fn pid(&self) -> Option<u32> {
            None
        }
        fn stderr_tail(&self) -> String {
            String::new()
        }
        async fn wait(&self) -> ExitInfo {
            ExitInfo { code: Some(0), signal: None }
        }
        async fn stop(&self, _: Duration) -> ExitInfo {
            ExitInfo { code: Some(0), signal: None }
        }
    }

    struct ScriptedSpawner {
        prompt_reply: StdMutex<Option<Value>>,
    }

    #[async_trait]
    impl Spawner for ScriptedSpawner {
        async fn spawn(&self, _: ProcessSpec) -> Result<ChildIo, AgentError> {
            let (client_stdout, mut agent_stdout) = tokio::io::duplex(8192);
            let (mut agent_stdin, client_stdin) = tokio::io::duplex(8192);
            let prompt_reply = self
                .prompt_reply
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| json!({ "result": { "stopReason": "cancelled" } }));
            tokio::spawn(async move {
                let mut lines = BufReader::new(&mut agent_stdin).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let msg: Value = serde_json::from_str(&line).expect("valid jsonrpc");
                    let id = msg.get("id").cloned().unwrap_or(Value::Null);
                    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                    match method {
                        "initialize" => {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "protocolVersion": 1, "agentCapabilities": {} }
                            });
                            let _ = agent_stdout.write_all(format!("{resp}\n").as_bytes()).await;
                        }
                        "session/new" => {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "sessionId": "s1" }
                            });
                            let _ = agent_stdout.write_all(format!("{resp}\n").as_bytes()).await;
                        }
                        "session/prompt" => {
                            let update = json!({
                                "jsonrpc": "2.0",
                                "method": "session/update",
                                "params": {
                                    "sessionId": "s1",
                                    "update": {
                                        "sessionUpdate": "usage_update",
                                        "_meta": {
                                            "antigravity": {
                                                "turnUsage": {
                                                    "cachedReadTokens": 101002,
                                                    "cachedWriteTokens": 0,
                                                    "inputTokens": 36300,
                                                    "outputTokens": 445,
                                                    "thoughtTokens": 240,
                                                    "totalTokens": 137747
                                                }
                                            }
                                        }
                                    }
                                }
                            });
                            let _ = agent_stdout.write_all(format!("{update}\n").as_bytes()).await;
                            let mut resp = prompt_reply.clone();
                            resp["jsonrpc"] = json!("2.0");
                            resp["id"] = id;
                            let _ = agent_stdout.write_all(format!("{resp}\n").as_bytes()).await;
                        }
                        _ => {}
                    }
                    let _ = agent_stdout.flush().await;
                }
            });
            Ok(ChildIo {
                stdin: Box::new(client_stdin),
                stdout: Box::new(client_stdout),
                control: Arc::new(TestControl),
            })
        }
    }

    fn allow_all_policy() -> Policy {
        Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Full,
            rules: [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
                .into_iter()
                .map(|action| PolicyRule { action, pattern: "*".into(), effect: Effect::Allow })
                .collect(),
        }
    }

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

    #[test]
    fn turn_usage_reads_cache_tokens_and_defaults_missing_cache_to_zero() {
        let with_cache = json!({
            "usage": {
                "cachedReadTokens": 101002,
                "cachedWriteTokens": 17,
                "inputTokens": 36300,
                "outputTokens": 445,
                "thoughtTokens": 240,
                "totalTokens": 137747
            }
        });
        assert_eq!(
            turn_usage(&with_cache),
            Some(Tokens {
                input: 36300,
                output: 445,
                cache_read: 101002,
                cache_write: 17,
                cost_usd: None,
            })
        );

        let without_cache = json!({
            "usage": {
                "inputTokens": 12,
                "outputTokens": 5
            }
        });
        assert_eq!(
            turn_usage(&without_cache),
            Some(Tokens { input: 12, output: 5, cache_read: 0, cache_write: 0, cost_usd: None })
        );
    }

    async fn run_scripted_turn(prompt_reply: Value) -> (Option<Outcome>, Vec<Tokens>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let launch = crate::launch::Launch::antigravity(PathBuf::from("/bin/true"), Vec::new());
        let spawner = Arc::new(ScriptedSpawner { prompt_reply: StdMutex::new(Some(prompt_reply)) });
        let host = Arc::new(Host::new(launch, spawner));
        let (tx, mut rx) = mpsc::channel(32);
        let spec = SessionSpec {
            isolation: Default::default(),
            resume_as: Default::default(),
            cwd: dir.path().to_path_buf(),
            model: None,
            effort: None,
            policy: allow_all_policy(),
            output_schema: None,
            resume: None,
            instructions: None,
            job_tools: None,
        };
        let session = open(host, spec, tx, None).await.expect("open");
        session.send("hi", SendMode::default()).await.expect("send");

        let mut token_events = Vec::new();
        let mut outcome = None;
        while let Some(event) =
            tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("event")
        {
            match event.body {
                EventBody::Tokens(tokens) => token_events.push(tokens),
                EventBody::TurnEnd(end) => {
                    outcome = Some(end.outcome);
                    break;
                }
                _ => {}
            }
        }
        session.close(Duration::from_secs(1)).await.expect("close");
        (outcome, token_events)
    }

    #[tokio::test]
    async fn usage_update_turn_usage_is_counted_when_prompt_returns_without_usage() {
        let (outcome, token_events) =
            run_scripted_turn(json!({ "result": { "stopReason": "cancelled" } })).await;
        assert_eq!(outcome, Some(Outcome::Interrupted));
        assert_eq!(
            token_events,
            vec![Tokens {
                input: 36300,
                output: 445,
                cache_read: 101002,
                cache_write: 0,
                cost_usd: None,
            }]
        );
    }

    #[tokio::test]
    async fn prompt_usage_is_not_double_counted_when_usage_update_also_arrives() {
        let (outcome, token_events) = run_scripted_turn(json!({
            "result": {
                "stopReason": "end_turn",
                "usage": {
                    "cachedReadTokens": 101002,
                    "cachedWriteTokens": 0,
                    "inputTokens": 36300,
                    "outputTokens": 445,
                    "thoughtTokens": 240,
                    "totalTokens": 137747
                }
            }
        }))
        .await;
        assert_eq!(outcome, Some(Outcome::Done));
        assert_eq!(
            token_events,
            vec![Tokens {
                input: 36300,
                output: 445,
                cache_read: 101002,
                cache_write: 0,
                cost_usd: None,
            }]
        );
    }

    #[tokio::test]
    async fn usage_update_turn_usage_is_counted_when_prompt_fails() {
        let (outcome, token_events) =
            run_scripted_turn(json!({ "error": { "code": -32603, "message": "internal error" } }))
                .await;
        assert_eq!(outcome, Some(Outcome::Failed));
        assert_eq!(
            token_events,
            vec![Tokens {
                input: 36300,
                output: 445,
                cache_read: 101002,
                cache_write: 0,
                cost_usd: None,
            }]
        );
    }
}

#[cfg(test)]
mod mcp_server_tests {
    use super::*;

    #[test]
    fn a_job_with_tools_gives_its_session_the_job_tools_only() {
        let plan = JobToolsPlan {
            program: PathBuf::from("/opt/yukioshi-agentd"),
            endpoint: PathBuf::from("/var/jobs/j1/j1.sock"),
            folder: PathBuf::from("/var/jobs/j1"),
            secret: "s3cret-value".into(),
            child: false,
        };
        let servers = mcp_servers(Some(&plan));
        assert_eq!(servers[0]["name"], "yukioshi-jobs");
        assert_eq!(servers[0]["env"][0]["value"], "s3cret-value");
        assert_eq!(mcp_servers(None), json!([]));
    }
}
