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
    AdapterEvent, AgentError, Answer, ChildControl, Decision, EventBody, Level, Outcome,
    ProcessSpec, SandboxPlan, Scope, SendMode, Session, Spawner, TurnEnd,
};

use yukioshi_agent_jobtools::redact::redact;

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
    /// Held while events are put in order: an answer writes its reply and sends its closing event
    /// under it, and the reader sends what the reply leads to only after that. Without it Claude's
    /// end of turn could reach the events before the request that it answers was closed.
    order: AsyncMutex<()>,
}

pub(crate) struct ClaudeSession {
    shared: Arc<Shared>,
    control: Arc<dyn ChildControl>,
}

/// Starts the process and does the handshake. Returns the session and the answer to `initialize`.
pub(crate) async fn start(
    spawner: &dyn Spawner,
    process: ProcessSpec,
    plan: &SandboxPlan,
    events: mpsc::Sender<AdapterEvent>,
) -> Result<(ClaudeSession, Value), AgentError> {
    let io = spawner.spawn_for(process, plan).await?;
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        writer: AsyncMutex::new(Some(io.stdin)),
        events,
        order: AsyncMutex::new(()),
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
        let _order = self.order.lock().await;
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
                translate_line(&line, &mut state)
            }
            Ok(Line::TooLong) => {
                lose_the_session(&shared, control.as_ref()).await;
                break;
            }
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

/// A line too long to read is lost, and it may have been a permission request, the end of a turn
/// or something unknown. Nothing can be waited for after it, so the turn ends with an error and
/// the process is ended. The exit is reported by `finish`.
async fn lose_the_session(shared: &Shared, control: &dyn ChildControl) {
    let turn_was_open = std::mem::take(&mut shared.lock().turn_open);
    let text = format!(
        "claude printed a line longer than {} bytes, which cannot be read. The session was ended.",
        lines::MAX_LINE
    );
    let mut out = notice_translation(Level::Error, text.clone());
    if turn_was_open {
        out.events.push(AdapterEvent {
            parent_tool: None,
            body: EventBody::TurnEnd(TurnEnd {
                outcome: Outcome::Failed,
                structured: None,
                error: Some(text),
                resets_at: None,
            }),
        });
    }
    shared.deliver(out).await;
    control.stop(CLOSE_GRACE).await;
}

/// The output ended: the open requests are closed, an open turn fails, and the exit is reported.
async fn finish(shared: &Shared, control: &dyn ChildControl) {
    let (closed, turn_was_open) = {
        let mut state = shared.lock();
        let closed: Vec<String> = state.open.drain().map(|(id, _)| id).collect();
        state.waiters.clear();
        state.calls.clear();
        (closed, std::mem::take(&mut state.turn_open))
    };
    let exit = control.wait().await;
    let stderr = redact(&control.stderr_tail());
    let mut out = Translation::default();
    for id in closed {
        out.events.push(AdapterEvent {
            parent_tool: None,
            body: EventBody::RequestClosed { id, answer: None },
        });
    }
    // An open turn is not failed here. The exit says why, and the engine restarts the job in a new
    // session (a failed turn would end the job at once).
    let failed = exit.code != Some(0) || exit.signal.is_some();
    let reason = if turn_was_open {
        Some(format!("claude ended before the turn finished. {}", stderr.trim()).trim().to_string())
    } else {
        failed.then(|| stderr.trim().to_string()).filter(|text| !text.is_empty())
    };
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
            Ok(Err(_)) => Err(AgentError::Exited(redact(&self.control.stderr_tail()))),
            Err(_) => {
                self.shared.lock().waiters.remove(&id);
                Err(AgentError::Timeout(CONTROL_TIMEOUT))
            }
        }
    }

    /// Answers a permission request: the reply is written, and a denied tool is marked.
    async fn answer_permission(
        &self,
        request_id: &str,
        tool_use_id: &str,
        input: &Value,
        answer: &Answer,
    ) -> Result<(), AgentError> {
        let (reply, denied) = match answer.decision {
            Decision::Allow => (permission_reply(request_id, Decision::Allow, input, None), false),
            Decision::Deny => {
                (permission_reply(request_id, Decision::Deny, input, answer.text.as_deref()), true)
            }
            Decision::Reply => {
                return Err(invalid_input("a permission request takes allow or deny"));
            }
        };
        self.shared.write(&reply).await?;
        if denied && let Some(tool) = self.shared.lock().tools.get_mut(tool_use_id) {
            tool.denied = true;
        }
        Ok(())
    }

    /// Answers one question of a questions call. The reply to the call is written when its last
    /// question is answered, or at once when one is declined. Returns the closed events of the other
    /// questions of the call that a decline closes.
    async fn answer_question(
        &self,
        request_id: &str,
        call_id: &str,
        index: usize,
        answer: &Answer,
    ) -> Result<Vec<AdapterEvent>, AgentError> {
        let value = match answer.decision {
            Decision::Allow => Some(
                answer
                    .option
                    .clone()
                    .ok_or_else(|| invalid_input("a question needs the id of an option"))?,
            ),
            // A chosen option may also come as a reply, so the client needs no special case.
            Decision::Reply => Some(
                answer
                    .text
                    .clone()
                    .or_else(|| answer.option.clone())
                    .ok_or_else(|| invalid_input("a reply to a question needs text"))?,
            ),
            Decision::Deny => None,
        };
        // The call is taken out under the lock while it is decided, so that no other answer can
        // complete it again. It goes back if the reply cannot be written.
        let (before, call) = {
            let mut state = self.shared.lock();
            let mut call = state.calls.remove(call_id).ok_or_else(|| {
                AgentError::Protocol(format!("no open question for request {request_id}"))
            })?;
            let before = call.clone();
            if let Some(value) = value.clone() {
                call.answers[index] = Some(value);
            }
            if value.is_some() && call.answers.iter().any(Option::is_none) {
                state.calls.insert(call_id.to_string(), call);
                return Ok(Vec::new());
            }
            (before, call)
        };
        let reply = match value {
            Some(_) => {
                let answers: Vec<(String, String)> = call
                    .questions
                    .iter()
                    .cloned()
                    .zip(call.answers.iter().flatten().cloned())
                    .collect();
                question_reply(&call.request_id, &call.input, &answers)
            }
            None => permission_reply(
                &call.request_id,
                Decision::Deny,
                &call.input,
                Some("The user declined to answer."),
            ),
        };
        if let Err(error) = self.shared.write(&reply).await {
            self.shared.lock().calls.insert(call_id.to_string(), before);
            return Err(error);
        }
        // The other questions of a declined call are still open: they are closed now.
        let mut others = Vec::new();
        for other in call.ids.iter().filter(|other| other.as_str() != request_id) {
            if self.shared.lock().open.remove(other).is_some() {
                others.push(AdapterEvent {
                    parent_tool: None,
                    body: EventBody::RequestClosed { id: other.clone(), answer: None },
                });
            }
        }
        Ok(others)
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
        // A process that stopped reading its input can block a write that holds the input for
        // ever. Waiting for it only for the grace time lets the process end on its own input close
        // first; after that it is killed, which closes the pipe and ends the write.
        if let Ok(mut writer) = tokio::time::timeout(grace, self.shared.writer.lock()).await {
            writer.take();
        }
        self.control.stop(grace).await;
    }
}

impl Drop for ClaudeSession {
    /// A session dropped before it was closed, such as a usage read that gave up, would keep
    /// its process and the open input of it for good. Such a process is ended here.
    fn drop(&mut self) {
        let open = self.shared.writer.try_lock().is_ok_and(|writer| writer.is_some());
        if !open {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let control = self.control.clone();
        runtime.spawn(async move {
            control.stop(CLOSE_GRACE).await;
        });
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
        match self.priority(mode) {
            Some(priority) => message["priority"] = json!(priority),
            // Without a running turn there is nothing to steer into, so the message is sent as
            // a turn of its own. Said to the user, since the steer did not join a turn.
            None if mode == SendMode::Steer => {
                let text = "no turn was running to steer into; the message starts a new turn";
                // Not awaited: this runs inside the engine's call, which may be the reader of events.
                let _ = self.shared.events.try_send(notice_event(Level::Info, text));
            }
            None => {}
        }
        // Marked before the write: a result that comes back at once must not find the turn closed.
        let was_open = std::mem::replace(&mut self.shared.lock().turn_open, true);
        if let Err(error) = self.shared.write(&message).await {
            self.shared.lock().turn_open = was_open;
            return Err(error);
        }
        Ok(())
    }

    async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), AgentError> {
        if answer.scope == Scope::Session {
            return Err(AgentError::Unsupported("an answer for the whole session"));
        }
        // Held until the closing events are sent, so that the reader cannot send what the reply
        // leads to first (see `Shared::order`).
        let _order = self.shared.order.lock().await;
        // The request is taken out before its reply is written, so that a second answer finds
        // nothing and cannot send a second decision, for instance an allow after a deny.
        let open = self
            .shared
            .lock()
            .open
            .remove(request_id)
            .ok_or_else(|| AgentError::Protocol(format!("no open request {request_id}")))?;
        let others = match &open {
            OpenRequest::Permission { tool_use_id, input } => self
                .answer_permission(request_id, tool_use_id, input, &answer)
                .await
                .map(|()| Vec::new()),
            OpenRequest::Question { call, index } => {
                self.answer_question(request_id, call, *index, &answer).await
            }
        };
        let others = match others {
            Ok(others) => others,
            Err(error) => {
                // Nothing reached claude, so the request stays open for another answer.
                self.shared.lock().open.insert(request_id.to_string(), open);
                return Err(error);
            }
        };
        let closed = AdapterEvent {
            parent_tool: None,
            body: EventBody::RequestClosed { id: request_id.to_string(), answer: Some(answer) },
        };
        for event in std::iter::once(closed).chain(others) {
            self.shared
                .events
                .send(event)
                .await
                .map_err(|_| AgentError::Exited("nobody reads the events any more".to_string()))?;
        }
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        self.request(json!({ "subtype": "interrupt" })).await.map(|_| ())
    }

    async fn close(&self, grace: Duration) -> Result<(), AgentError> {
        self.stop(grace).await;
        Ok(())
    }
}

/// Allows a questions call with its answers, as Claude Code expects: the questions again, with
/// `answers` keyed by question text.
fn question_reply(request_id: &str, input: &Value, answers: &[(String, String)]) -> Value {
    let mut updated: Map<String, Value> = input.as_object().cloned().unwrap_or_default();
    let answers: Map<String, Value> =
        answers.iter().map(|(question, value)| (question.clone(), json!(value))).collect();
    updated.insert("answers".to_string(), Value::Object(answers));
    control_success(
        request_id,
        json!({ "behavior": "allow", "updatedInput": Value::Object(updated) }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::{AsyncWrite, DuplexStream};
    use yukioshi_agent_protocol::ExitInfo;

    /// A process that does not read its input. Ending it closes the pipe of its input.
    struct SilentProcess {
        pipe: Mutex<Option<DuplexStream>>,
    }

    #[async_trait]
    impl ChildControl for SilentProcess {
        fn pid(&self) -> Option<u32> {
            None
        }

        fn stderr_tail(&self) -> String {
            String::new()
        }

        async fn wait(&self) -> ExitInfo {
            ExitInfo::default()
        }

        async fn stop(&self, grace: Duration) -> ExitInfo {
            tokio::time::sleep(grace).await;
            drop(self.pipe.lock().unwrap_or_else(PoisonError::into_inner).take());
            ExitInfo { code: None, signal: Some(9) }
        }
    }

    #[tokio::test]
    async fn stop_ends_a_process_that_does_not_read_its_input() {
        let (stdin, pipe) = tokio::io::duplex(64);
        let control = Arc::new(SilentProcess { pipe: Mutex::new(Some(pipe)) });
        let (events, _received) = mpsc::channel(8);
        let writer: Box<dyn AsyncWrite + Send + Unpin> = Box::new(stdin);
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            writer: AsyncMutex::new(Some(writer)),
            events,
            order: AsyncMutex::new(()),
        });
        let session = ClaudeSession { shared: shared.clone(), control };
        let writing = shared.clone();
        // Far more than the pipe holds, so this write waits for a read that never comes.
        tokio::spawn(async move {
            let _ = writing.write(&json!({ "data": "x".repeat(4096) })).await;
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        tokio::time::timeout(Duration::from_secs(5), session.stop(Duration::from_millis(50)))
            .await
            .expect("stop must end the process even while a write is stuck");
    }

    /// Records that the process was asked to end.
    struct StopSpy {
        stopped: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl ChildControl for StopSpy {
        fn pid(&self) -> Option<u32> {
            None
        }

        fn stderr_tail(&self) -> String {
            String::new()
        }

        async fn wait(&self) -> ExitInfo {
            ExitInfo::default()
        }

        async fn stop(&self, _grace: Duration) -> ExitInfo {
            self.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
            ExitInfo::default()
        }
    }

    #[tokio::test]
    async fn a_session_dropped_before_it_was_closed_ends_its_process() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let stopped = Arc::new(AtomicBool::new(false));
        let control = Arc::new(StopSpy { stopped: stopped.clone() });
        let (stdin, _pipe) = tokio::io::duplex(64);
        let writer: Box<dyn AsyncWrite + Send + Unpin> = Box::new(stdin);
        let (events, _received) = mpsc::channel(8);
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            writer: AsyncMutex::new(Some(writer)),
            events,
            order: AsyncMutex::new(()),
        });
        // A usage read that gave up drops the session like this, with its input still open.
        drop(ClaudeSession { shared, control });

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !stopped.load(Ordering::SeqCst) {
            assert!(tokio::time::Instant::now() < deadline, "the process was never ended");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::AsyncBufReadExt;

    /// A process that ends at once when it is asked to.
    struct QuickProcess;

    #[async_trait]
    impl ChildControl for QuickProcess {
        fn pid(&self) -> Option<u32> {
            None
        }

        fn stderr_tail(&self) -> String {
            String::new()
        }

        async fn wait(&self) -> ExitInfo {
            ExitInfo::default()
        }

        async fn stop(&self, _grace: Duration) -> ExitInfo {
            ExitInfo { code: None, signal: Some(15) }
        }
    }

    /// Records whether the session was marked as open when its input was written, and fails the
    /// write when asked to.
    struct ProbeWriter {
        shared: std::sync::Weak<Shared>,
        open_seen: Arc<AtomicBool>,
        fail: bool,
    }

    impl AsyncWrite for ProbeWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            if let Some(shared) = this.shared.upgrade() {
                this.open_seen.store(shared.lock().turn_open, Ordering::SeqCst);
            }
            if this.fail {
                return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed")));
            }
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn session_with_probe(
        fail: bool,
        open_seen: Arc<AtomicBool>,
    ) -> (ClaudeSession, Arc<Shared>, mpsc::Receiver<AdapterEvent>) {
        let (events, received) = mpsc::channel(8);
        let shared = Arc::new_cyclic(|weak| {
            let writer: Box<dyn AsyncWrite + Send + Unpin> =
                Box::new(ProbeWriter { shared: weak.clone(), open_seen, fail });
            Shared {
                state: Mutex::new(State::default()),
                writer: AsyncMutex::new(Some(writer)),
                events,
                order: AsyncMutex::new(()),
            }
        });
        let control = Arc::new(QuickProcess);
        (ClaudeSession { shared: shared.clone(), control }, shared, received)
    }

    /// A process that prints a secret on stderr and exits with an error.
    struct FailedProcess;

    #[async_trait]
    impl ChildControl for FailedProcess {
        fn pid(&self) -> Option<u32> {
            None
        }

        fn stderr_tail(&self) -> String {
            "fatal: token sk-abcdefghijk123 rejected".to_string()
        }

        async fn wait(&self) -> ExitInfo {
            ExitInfo { code: Some(1), signal: None }
        }

        async fn stop(&self, _grace: Duration) -> ExitInfo {
            ExitInfo { code: Some(1), signal: None }
        }
    }

    #[tokio::test]
    async fn an_exit_reason_has_no_secret_from_stderr() {
        let (events, mut received) = mpsc::channel(8);
        let shared = Shared {
            state: Mutex::new(State::default()),
            writer: AsyncMutex::new(None),
            events,
            order: AsyncMutex::new(()),
        };
        finish(&shared, &FailedProcess).await;
        let mut reasons = Vec::new();
        while let Ok(event) = received.try_recv() {
            if let EventBody::Exit { reason, .. } = event.body {
                reasons.push(reason);
            }
        }
        assert_eq!(reasons, vec![Some("fatal: token [redacted] rejected".to_string())]);
    }

    #[tokio::test]
    async fn a_turn_is_open_while_its_message_is_written() {
        let open_seen = Arc::new(AtomicBool::new(false));
        let (session, _shared, _received) = session_with_probe(false, open_seen.clone());
        session.send("hello", SendMode::Queue).await.expect("sent");
        assert!(open_seen.load(Ordering::SeqCst), "a result that comes first must not be lost");
    }

    #[tokio::test]
    async fn a_steer_with_no_running_turn_says_that_it_starts_one() {
        let (session, _shared, mut received) =
            session_with_probe(false, Arc::new(AtomicBool::new(false)));
        session.send("hello", SendMode::Steer).await.expect("sent");
        let mut texts = Vec::new();
        while let Ok(event) = received.try_recv() {
            if let EventBody::Notice { text, .. } = event.body {
                texts.push(text);
            }
        }
        assert_eq!(texts.len(), 1, "the user is told the steer became a new turn");
        assert!(texts[0].contains("starts a new turn"), "{texts:?}");
    }

    #[tokio::test]
    async fn a_failed_write_takes_the_turn_open_mark_back() {
        let (session, shared, _received) =
            session_with_probe(true, Arc::new(AtomicBool::new(false)));
        assert!(session.send("hello", SendMode::Queue).await.is_err());
        assert!(!shared.lock().turn_open);
    }

    #[tokio::test]
    async fn two_answers_to_one_request_write_one_reply() {
        let (stdin, mut replies) = tokio::io::duplex(16);
        let (events, _received) = mpsc::channel(8);
        let writer: Box<dyn AsyncWrite + Send + Unpin> = Box::new(stdin);
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            writer: AsyncMutex::new(Some(writer)),
            events,
            order: AsyncMutex::new(()),
        });
        shared.lock().open.insert(
            "R1".to_string(),
            OpenRequest::Permission { tool_use_id: "t1".into(), input: json!({}) },
        );
        let session = ClaudeSession { shared, control: Arc::new(QuickProcess) };
        let allow =
            Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None };
        let deny =
            Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None };

        let reading = async {
            let mut lines = tokio::io::BufReader::new(&mut replies).lines();
            let mut seen = 0;
            while let Ok(Ok(Some(_))) =
                tokio::time::timeout(Duration::from_millis(300), lines.next_line()).await
            {
                seen += 1;
            }
            seen
        };
        let (first, second, seen) =
            tokio::join!(session.answer("R1", allow), session.answer("R1", deny), reading);
        assert_eq!(first.is_ok() as u8 + second.is_ok() as u8, 1, "only one answer counts");
        assert_eq!(seen, 1, "one reply goes to claude");
    }

    #[tokio::test]
    async fn a_line_over_the_limit_ends_the_turn_with_an_error() {
        let (events, mut received) = mpsc::channel(16);
        let (stdin, _pipe) = tokio::io::duplex(64);
        let writer: Box<dyn AsyncWrite + Send + Unpin> = Box::new(stdin);
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            writer: AsyncMutex::new(Some(writer)),
            events,
            order: AsyncMutex::new(()),
        });
        shared.lock().turn_open = true;
        let (mut output, output_read) = tokio::io::duplex(64 * 1024);
        let stdout: Box<dyn AsyncRead + Send + Unpin> = Box::new(output_read);
        // The line never ends, and the output stays open, as a process that went silent would.
        tokio::spawn(async move {
            let mut line = vec![b'x'; lines::MAX_LINE + 1];
            line.push(b'\n');
            let _ = output.write_all(&line).await;
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        tokio::spawn(read_output(
            tokio::io::BufReader::new(stdout),
            Arc::new(QuickProcess),
            shared,
        ));

        let end = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = received.recv().await {
                if let EventBody::TurnEnd(end) = event.body {
                    return Some(end);
                }
            }
            None
        })
        .await
        .expect("the turn must end, not wait for the lost line")
        .expect("a turn end");
        assert_eq!(end.outcome, Outcome::Failed);
        assert!(end.error.is_some_and(|text| text.contains("longer than")));
    }
}
