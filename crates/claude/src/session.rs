//! One `claude` process with one session. A task reads its output and turns it into events. The
//! session calls write to its input.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use yukioshi_agent_protocol::{
    AdapterEvent, AgentError, Answer, ChildControl, Decision, EventBody, Level, Outcome, Policy,
    ProcessSpec, ProjectRoot, Scope, SendMode, Session, Spawner, TurnEnd,
};

use crate::lines::{self, Line};
use crate::state::{OpenRequest, State};
use crate::translate::{
    Translation, control_success, notice_event, notice_translation, permission_reply,
    translate_line,
};

/// How long a call to Claude Code may wait for its answer.
pub(crate) const CONTROL_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a process may take to end after its input is closed, before it is killed.
pub(crate) const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// What the reader task and the session calls share.
pub(crate) struct Shared {
    state: Mutex<State>,
    writer: AsyncMutex<Option<Box<dyn AsyncWrite + Send + Unpin>>>,
    events: mpsc::Sender<AdapterEvent>,
    policy: Policy,
    project: ProjectRoot,
}

pub(crate) struct ClaudeSession {
    shared: Arc<Shared>,
    control: Arc<dyn ChildControl>,
}

/// Starts the process and does the handshake. Returns the session and the answer to `initialize`.
pub(crate) async fn start(
    spawner: &dyn Spawner,
    process: ProcessSpec,
    policy: Policy,
    project: ProjectRoot,
    events: mpsc::Sender<AdapterEvent>,
) -> Result<(ClaudeSession, Value), AgentError> {
    let io = spawner.spawn(process).await?;
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        writer: AsyncMutex::new(Some(io.stdin)),
        events,
        policy,
        project,
    });
    let session = ClaudeSession { shared: shared.clone(), control: io.control.clone() };
    let stdout = BufReader::new(io.stdout);
    tokio::spawn(read_output(stdout, io.control, shared));
    match session.request(json!({ "subtype": "initialize" })).await {
        Ok(answer) => Ok((session, answer)),
        Err(error) => {
            session.control.stop(CLOSE_GRACE).await;
            Err(error)
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn write(&self, value: &Value) -> Result<(), AgentError> {
        let mut writer = self.writer.lock().await;
        let stream = writer
            .as_mut()
            .ok_or_else(|| AgentError::Exited("the session is closed".to_string()))?;
        let mut line = value.to_string();
        line.push('\n');
        stream.write_all(line.as_bytes()).await?;
        stream.flush().await?;
        Ok(())
    }

    /// Sends the events of one line. `false` when nobody reads the events any more.
    async fn deliver(&self, out: Translation) -> bool {
        for reply in out.replies {
            if let Err(error) = self.write(&reply).await {
                let text = format!("could not answer claude: {error}");
                if self.events.send(notice_event(Level::Warning, text)).await.is_err() {
                    return false;
                }
            }
        }
        for event in out.events {
            if self.events.send(event).await.is_err() {
                return false;
            }
        }
        true
    }
}

async fn read_output(
    mut stdout: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    control: Arc<dyn ChildControl>,
    shared: Arc<Shared>,
) {
    loop {
        let out = match lines::next_line(&mut stdout, lines::MAX_LINE).await {
            Ok(Line::End) => break,
            Ok(Line::Text(line)) if line.trim().is_empty() => continue,
            Ok(Line::Text(line)) => {
                let mut state = shared.lock();
                translate_line(&line, &mut state, &shared.policy, &shared.project)
            }
            Ok(Line::TooLong) => notice_translation(
                Level::Warning,
                format!(
                    "claude printed a line longer than {} bytes; it was skipped",
                    lines::MAX_LINE
                ),
            ),
            Err(error) => {
                // Without its output the session cannot go on. The exit is reported below.
                let out = notice_translation(
                    Level::Error,
                    format!("reading the output of claude failed: {error}"),
                );
                shared.deliver(out).await;
                break;
            }
        };
        if !shared.deliver(out).await {
            control.stop(CLOSE_GRACE).await;
            return;
        }
    }
    finish(&shared, control.as_ref()).await;
}

/// The output ended: the open requests are closed, an open turn fails, and the exit is reported.
async fn finish(shared: &Shared, control: &dyn ChildControl) {
    let (closed, turn_was_open) = {
        let mut state = shared.lock();
        let closed: Vec<String> = state.open.drain().map(|(id, _)| id).collect();
        state.waiters.clear();
        (closed, std::mem::take(&mut state.turn_open))
    };
    let exit = control.wait().await;
    let stderr = control.stderr_tail();
    let mut out = Translation::default();
    for id in closed {
        out.events.push(AdapterEvent {
            parent_tool: None,
            body: EventBody::RequestClosed { id, answer: None },
        });
    }
    if turn_was_open {
        let error = format!("claude ended before the turn finished. {}", stderr.trim());
        out.events.push(AdapterEvent {
            parent_tool: None,
            body: EventBody::TurnEnd(TurnEnd {
                outcome: Outcome::Failed,
                structured: None,
                error: Some(error.trim().to_string()),
                resets_at: None,
            }),
        });
    }
    let failed = exit.code != Some(0) || exit.signal.is_some();
    let reason = failed.then(|| stderr.trim().to_string()).filter(|text| !text.is_empty());
    out.events.push(AdapterEvent {
        parent_tool: None,
        body: EventBody::Exit { code: exit.code, reason },
    });
    shared.deliver(out).await;
}

fn invalid_input(text: &str) -> AgentError {
    AgentError::Io(io::Error::new(io::ErrorKind::InvalidInput, text))
}

impl ClaudeSession {
    /// A call to Claude Code that is answered with a `control_response`.
    pub(crate) async fn request(&self, payload: Value) -> Result<Value, AgentError> {
        let (waiter, answer) = oneshot::channel();
        let id = {
            let mut state = self.shared.lock();
            let id = state.new_request_id();
            state.waiters.insert(id.clone(), waiter);
            id
        };
        let message = json!({ "type": "control_request", "request_id": id, "request": payload });
        if let Err(error) = self.shared.write(&message).await {
            self.shared.lock().waiters.remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(CONTROL_TIMEOUT, answer).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(text))) => Err(AgentError::Protocol(text)),
            Ok(Err(_)) => Err(AgentError::Exited(self.control.stderr_tail())),
            Err(_) => {
                self.shared.lock().waiters.remove(&id);
                Err(AgentError::Timeout(CONTROL_TIMEOUT))
            }
        }
    }

    /// The `get_usage` answer. Costs no quota.
    pub(crate) async fn usage(&self) -> Result<Value, AgentError> {
        self.request(json!({ "subtype": "get_usage", "skip_behaviors": true })).await
    }

    fn priority(&self, mode: SendMode) -> Option<&'static str> {
        if !self.shared.lock().turn_open {
            return None;
        }
        match mode {
            // `next` joins the running turn after its running tool calls, as recorded in 2.5.
            SendMode::Steer => Some("next"),
            SendMode::Queue => Some("later"),
        }
    }

    /// The process ends when its input is closed. After `grace` it is killed.
    pub(crate) async fn stop(&self, grace: Duration) {
        self.shared.writer.lock().await.take();
        self.control.stop(grace).await;
    }
}

#[async_trait]
impl Session for ClaudeSession {
    fn native_session_id(&self) -> Option<String> {
        self.shared.lock().native_session_id.clone()
    }

    async fn send(&self, text: &str, mode: SendMode) -> Result<(), AgentError> {
        if text.trim().is_empty() {
            return Err(invalid_input("the message is empty"));
        }
        let mut message = json!({
            "type": "user",
            "message": { "role": "user", "content": text },
            "parent_tool_use_id": null,
        });
        if let Some(priority) = self.priority(mode) {
            message["priority"] = json!(priority);
        }
        self.shared.write(&message).await?;
        self.shared.lock().turn_open = true;
        Ok(())
    }

    async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), AgentError> {
        if answer.scope == Scope::Session {
            return Err(AgentError::Unsupported("an answer for the whole session"));
        }
        let (reply, denied_tool) = {
            let state = self.shared.lock();
            let open = state
                .open
                .get(request_id)
                .ok_or_else(|| AgentError::Protocol(format!("no open request {request_id}")))?;
            answer_reply(request_id, open, &answer)?
        };
        self.shared.write(&reply).await?;
        {
            let mut state = self.shared.lock();
            state.open.remove(request_id);
            if let Some(tool) = denied_tool.and_then(|id| state.tools.get_mut(&id)) {
                tool.denied = true;
            }
        }
        let closed = AdapterEvent {
            parent_tool: None,
            body: EventBody::RequestClosed { id: request_id.to_string(), answer: Some(answer) },
        };
        self.shared
            .events
            .send(closed)
            .await
            .map_err(|_| AgentError::Exited("nobody reads the events any more".to_string()))
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        self.request(json!({ "subtype": "interrupt" })).await.map(|_| ())
    }

    async fn close(&self, grace: Duration) -> Result<(), AgentError> {
        self.stop(grace).await;
        Ok(())
    }
}

/// The `control_response` for an answer, and the tool to mark as denied, if any.
fn answer_reply(
    request_id: &str,
    open: &OpenRequest,
    answer: &Answer,
) -> Result<(Value, Option<String>), AgentError> {
    match open {
        OpenRequest::Permission { tool_use_id, input } => match answer.decision {
            Decision::Allow => {
                Ok((permission_reply(request_id, Decision::Allow, input, None), None))
            }
            Decision::Deny => {
                let reply =
                    permission_reply(request_id, Decision::Deny, input, answer.text.as_deref());
                Ok((reply, Some(tool_use_id.clone())))
            }
            Decision::Reply => Err(invalid_input("a permission request takes allow or deny")),
        },
        OpenRequest::Question { question, input } => {
            let value = match answer.decision {
                Decision::Allow => answer
                    .option
                    .clone()
                    .ok_or_else(|| invalid_input("a question needs the id of an option"))?,
                Decision::Reply => answer
                    .text
                    .clone()
                    .ok_or_else(|| invalid_input("a reply to a question needs text"))?,
                Decision::Deny => {
                    let reply = permission_reply(
                        request_id,
                        Decision::Deny,
                        input,
                        Some("The user declined to answer."),
                    );
                    return Ok((reply, None));
                }
            };
            Ok((question_reply(request_id, question, input, value), None))
        }
    }
}

/// Allows a question with its answer, as Claude Code expects: the questions again, with `answers`.
fn question_reply(request_id: &str, question: &str, input: &Value, value: String) -> Value {
    let mut updated: Map<String, Value> = input.as_object().cloned().unwrap_or_default();
    updated.insert("answers".to_string(), json!({ question: value }));
    control_success(
        request_id,
        json!({ "behavior": "allow", "updatedInput": Value::Object(updated) }),
    )
}
