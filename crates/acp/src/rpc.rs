//! One ACP process: JSON-RPC 2.0 over its stdin and stdout, shared by all its sessions.
//! A reader task routes what the agent sends to the session it belongs to. Requests that need
//! an answer from the user wait in a table until `answer` or `interrupt` settles them.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex as StdMutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader},
    sync::{Semaphore, mpsc, oneshot},
};
use yukioshi_agent_jobtools::redact::redact;
use yukioshi_agent_protocol::{
    Action, AdapterEvent, AgentError, Answer, ChildControl, ChildIo, Decision, EventBody, Level,
    Request, RequestKind, Tokens,
};

use crate::{
    files,
    lines::{self, Line},
    map::{self, Reply, Tools},
    permission::{self, Choice},
    wire::clip,
    wire::{self, Caps},
};

pub(crate) const OUTGOING_LIMIT: usize = 64;
const MAX_LINE: usize = 16 * 1024 * 1024;
const MAX_OPEN_REQUESTS: usize = 256;
const MAX_FILE_REQUESTS: usize = 8;
const STOP_GRACE: Duration = Duration::from_secs(2);
const NOTICE_NAME_LIMIT: usize = 80;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const AUTH_REQUIRED: i64 = -32000;
/// `session/load` or `session/resume` for a session the agent does not keep (`agy acp`).
pub(crate) const SESSION_NOT_FOUND: i64 = -32002;
const REQUEST_LIMIT: Duration = Duration::from_secs(60);

/// Why a call to the agent produced no result.
#[derive(Debug)]
pub(crate) enum CallError {
    Rpc { code: i64, message: String },
    Exited,
    Timeout,
}

/// Where the events of one session go, and what the policy says about it.
pub(crate) struct Route {
    pub(crate) events: mpsc::Sender<AdapterEvent>,
    pub(crate) cwd: PathBuf,
    pub(crate) tools: Tools,
    pub(crate) reply: Reply,
    /// Whether the program asks before it acts. Then every tool with an effect has to be allowed
    /// by a permission request before it completes, or the agent is not doing what it was told.
    pub(crate) watched: bool,
    /// Tool calls that an allow answered: by a rule of the policy, or by the user.
    pub(crate) allowed: HashSet<String>,
    /// Set while the agent replays a loaded history. The job already has that history, so its
    /// updates are read (to keep the tool state right) but not forwarded.
    pub(crate) replaying: bool,
}

impl Route {
    pub(crate) fn new(events: mpsc::Sender<AdapterEvent>, cwd: PathBuf) -> Self {
        Self {
            events,
            cwd,
            tools: Tools::default(),
            reply: Reply::default(),
            watched: false,
            allowed: HashSet::new(),
            replaying: false,
        }
    }

    pub(crate) fn watched(mut self, on: bool) -> Self {
        self.watched = on;
        self
    }

    pub(crate) fn replaying(mut self, on: bool) -> Self {
        self.replaying = on;
        self
    }
}

/// The parameters of one `fs/read_text_file` request.
struct ReadArgs {
    session: String,
    key: String,
    path: String,
    line: Option<u64>,
    limit: Option<u64>,
}

/// A copy of what the backend needs from a route, taken without holding the lock.
struct RouteView {
    sink: mpsc::Sender<AdapterEvent>,
    cwd: PathBuf,
}

/// A request from the agent that waits for the user.
enum Waiting {
    Permission { session: String, rpc_id: Value, choices: Vec<Choice>, tool_call: Option<String> },
    Question { session: String, rpc_id: Value },
    File { session: String, decide: oneshot::Sender<bool> },
}

impl Waiting {
    fn session(&self) -> &str {
        match self {
            Self::Permission { session, .. }
            | Self::Question { session, .. }
            | Self::File { session, .. } => session,
        }
    }
}

struct Pending {
    reply: oneshot::Sender<Result<Value, CallError>>,
    /// Registered for the session that this call creates, once the answer arrives. The reader does
    /// this itself, so no update for the new session can arrive before the route exists.
    adopt: Option<Route>,
}

pub(crate) struct Shared {
    outgoing: mpsc::Sender<Value>,
    next_id: AtomicU64,
    alive: AtomicBool,
    file_slots: Arc<Semaphore>,
    pending: StdMutex<HashMap<u64, Pending>>,
    routes: StdMutex<HashMap<String, Route>>,
    waiting: StdMutex<HashMap<String, Waiting>>,
    models: StdMutex<Vec<yukioshi_agent_protocol::ModelInfo>>,
    /// Stops the process, for an agent that acts without the request it needs.
    control: Arc<dyn ChildControl>,
}

/// A running ACP process.
pub(crate) struct Process {
    shared: Arc<Shared>,
    control: Arc<dyn ChildControl>,
    pub(crate) caps: Caps,
}

fn locked<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Process {
    /// Starts the tasks that read and write the pipes. The caller still has to `initialize`.
    pub(crate) fn start(io: ChildIo) -> Self {
        let ChildIo { stdin, stdout, control } = io;
        let (outgoing, rx) = mpsc::channel(OUTGOING_LIMIT);
        let shared = Arc::new(Shared {
            outgoing,
            next_id: AtomicU64::new(0),
            alive: AtomicBool::new(true),
            file_slots: Arc::new(Semaphore::new(MAX_FILE_REQUESTS)),
            pending: StdMutex::new(HashMap::new()),
            routes: StdMutex::new(HashMap::new()),
            waiting: StdMutex::new(HashMap::new()),
            models: StdMutex::new(Vec::new()),
            control: control.clone(),
        });
        tokio::spawn(write_loop(stdin, rx));
        let reader = shared.clone();
        let watch = control.clone();
        tokio::spawn(async move {
            read_loop(stdout, &reader).await;
            let info = watch.stop(STOP_GRACE).await;
            reader.finish(info.code, &watch.stderr_tail()).await;
        });
        Self { shared, control, caps: Caps::default() }
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::SeqCst)
    }

    pub(crate) fn models(&self) -> Vec<yukioshi_agent_protocol::ModelInfo> {
        locked(&self.shared.models).clone()
    }

    pub(crate) fn set_models(&self, models: Vec<yukioshi_agent_protocol::ModelInfo>) {
        *locked(&self.shared.models) = models;
    }

    pub(crate) async fn call(
        &self,
        method: &str,
        params: Value,
        limit: Option<Duration>,
    ) -> Result<Value, CallError> {
        self.shared.call(method, params, None, limit).await
    }

    /// Calls a method that creates a session. The route is registered when the answer arrives.
    pub(crate) async fn call_creating(
        &self,
        method: &str,
        params: Value,
        route: Route,
    ) -> Result<Value, CallError> {
        self.shared.call(method, params, Some(route), Some(REQUEST_LIMIT)).await
    }

    pub(crate) fn add_route(&self, session: &str, route: Route) {
        locked(&self.shared.routes).insert(session.to_string(), route);
    }

    pub(crate) fn remove_route(&self, session: &str) {
        locked(&self.shared.routes).remove(session);
    }

    /// Starts or stops judging the tool calls of a session route (see `unasked_effect`).
    pub(crate) fn watch(&self, session: &str, on: bool) {
        if let Some(route) = locked(&self.shared.routes).get_mut(session) {
            route.watched = on;
        }
    }

    /// Ends the replay of a loaded history: later updates of the session are forwarded again.
    pub(crate) fn end_replay(&self, session: &str) {
        if let Some(route) = locked(&self.shared.routes).get_mut(session) {
            route.replaying = false;
        }
    }

    pub(crate) async fn notify(&self, method: &str, params: Value) -> Result<(), CallError> {
        self.shared.send(json!({ "jsonrpc": "2.0", "method": method, "params": params })).await
    }

    /// Answers an open request of `session`. A request that cannot take this answer stays open.
    pub(crate) async fn answer(
        &self,
        session: &str,
        request_id: &str,
        answer: &Answer,
    ) -> Result<(), AgentError> {
        let entry = {
            let mut waiting = locked(&self.shared.waiting);
            match waiting.get(request_id) {
                Some(entry) if entry.session() == session => {}
                _ => return Err(AgentError::Protocol(format!("no open request {request_id}"))),
            }
            waiting.remove(request_id)
        };
        let Some(entry) = entry else {
            return Ok(());
        };
        let mut answered = answer.clone();
        match entry {
            Waiting::Permission { session: owner, rpc_id, choices, tool_call } => {
                let Some(reply) = permission::reply_for(&choices, answer) else {
                    locked(&self.shared.waiting).insert(
                        request_id.to_string(),
                        Waiting::Permission { session: owner, rpc_id, choices, tool_call },
                    );
                    return Err(AgentError::Protocol(
                        "this request takes allow or deny, not a reply".into(),
                    ));
                };
                if let Some(text) = reply.notice {
                    self.shared.notice_session(session, Level::Info, text).await;
                }
                if reply.answer.decision == Decision::Allow {
                    self.shared.allow(session, tool_call.as_deref());
                }
                self.shared.reply(rpc_id, Ok(reply.outcome)).await;
                answered = reply.answer;
            }
            Waiting::Question { rpc_id, .. } => {
                self.shared.reply(rpc_id, Ok(permission::elicitation_result(answer))).await;
            }
            Waiting::File { decide, .. } => {
                let _ = decide.send(answer.decision == Decision::Allow);
            }
        }
        self.shared.close_request(session, request_id, Some(answered)).await;
        Ok(())
    }

    /// Asks the agent to end the running turn, and answers its open requests as cancelled.
    pub(crate) async fn interrupt(&self, session: &str) {
        let _ = self.notify("session/cancel", json!({ "sessionId": session })).await;
        self.shared.cancel_open(session).await;
    }

    /// The session's reply text that is not sent yet, whether it was cut, and any turn usage
    /// captured from `usage_update`. Starts them again.
    pub(crate) fn finish_turn(&self, session: &str) -> (String, bool, Option<Tokens>) {
        locked(&self.shared.routes)
            .get_mut(session)
            .map(|route| {
                let (text, cut) = route.reply.finish();
                (text, cut, route.tools.take_usage())
            })
            .unwrap_or_default()
    }

    pub(crate) async fn stop(&self, grace: Duration) {
        self.control.stop(grace).await;
    }
}

impl Shared {
    async fn call(
        &self,
        method: &str,
        params: Value,
        adopt: Option<Route>,
        limit: Option<Duration>,
    ) -> Result<Value, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        locked(&self.pending).insert(id, Pending { reply, adopt });
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Err(err) = self.send(request).await {
            locked(&self.pending).remove(&id);
            return Err(err);
        }
        let received = match limit {
            Some(limit) => match tokio::time::timeout(limit, answer).await {
                Ok(received) => received,
                Err(_) => {
                    locked(&self.pending).remove(&id);
                    return Err(CallError::Timeout);
                }
            },
            None => answer.await,
        };
        received.unwrap_or(Err(CallError::Exited))
    }

    async fn send(&self, message: Value) -> Result<(), CallError> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(CallError::Exited);
        }
        self.outgoing.send(message).await.map_err(|_| CallError::Exited)
    }

    async fn reply(&self, rpc_id: Value, outcome: Result<Value, CallError>) {
        let message = match outcome {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": rpc_id, "result": result }),
            Err(CallError::Rpc { code, message }) => {
                json!({ "jsonrpc": "2.0", "id": rpc_id, "error": { "code": code, "message": message } })
            }
            Err(_) => {
                json!({ "jsonrpc": "2.0", "id": rpc_id, "error": { "code": INTERNAL_ERROR, "message": "internal error" } })
            }
        };
        let _ = self.outgoing.send(message).await;
    }

    async fn reply_error(&self, rpc_id: Value, code: i64, message: &str) {
        self.reply(rpc_id, Err(CallError::Rpc { code, message: message.to_string() })).await;
    }

    async fn dispatch(self: &Arc<Self>, text: &str) {
        let message: Value = match serde_json::from_str(text) {
            Ok(message) => message,
            Err(_) => {
                let note =
                    format!("an unreadable line from the agent ({} bytes) was ignored", text.len());
                return self.notice_all(Level::Warning, &note).await;
            }
        };
        let method = message.get("method").and_then(Value::as_str).map(str::to_string);
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, id) {
            (Some(method), Some(id)) => self.request(&method, id, &params).await,
            (Some(method), None) => self.notification(&method, &params).await,
            (None, Some(id))
                if message.get("result").is_some() || message.get("error").is_some() =>
            {
                self.response(id, &message).await
            }
            _ => {
                self.notice_all(
                    Level::Warning,
                    "a message from the agent without a method or result was ignored",
                )
                .await
            }
        }
    }

    async fn response(&self, id: Value, message: &Value) {
        let Some(key) = id.as_u64() else {
            return self
                .notice_all(
                    Level::Warning,
                    "an answer from the agent with an unknown id was ignored",
                )
                .await;
        };
        let Some(Pending { reply, adopt }) = locked(&self.pending).remove(&key) else {
            return;
        };
        let outcome = match message.get("error") {
            Some(error) => Err(CallError::Rpc {
                code: error.get("code").and_then(Value::as_i64).unwrap_or(INTERNAL_ERROR),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("error without a message")
                    .to_string(),
            }),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        if let (Ok(result), Some(route)) = (&outcome, adopt)
            && let Some(session) = result.get("sessionId").and_then(Value::as_str)
        {
            locked(&self.routes).insert(session.to_string(), route);
        }
        let _ = reply.send(outcome);
    }

    async fn notification(&self, method: &str, params: &Value) {
        if method != "session/update" {
            let note =
                format!("the agent sent {}, which is not shown", clip(method, NOTICE_NAME_LIMIT));
            return self.notice_all(Level::Info, &note).await;
        }
        let Some(session) = params.get("sessionId").and_then(Value::as_str) else {
            return self
                .notice_all(Level::Warning, "an update without a session was ignored")
                .await;
        };
        let update = params.get("update").unwrap_or(&Value::Null);
        if update.get("sessionUpdate").and_then(Value::as_str) == Some("config_option_update") {
            *locked(&self.models) =
                wire::models_from_config(update.get("configOptions").unwrap_or(&Value::Null));
        }
        let (sink, mut events, unasked) = {
            let mut routes = locked(&self.routes);
            let Some(route) = routes.get_mut(session) else {
                return;
            };
            let unasked = if route.watched {
                unasked_effect(update, &route.tools, &route.allowed)
            } else {
                None
            };
            let events = map::session_update(update, &mut route.tools);
            let events = if route.replaying { Vec::new() } else { route.reply.split(events) };
            (route.events.clone(), events, unasked)
        };
        if let Some(id) = unasked {
            let note = format!(
                "the agent finished tool call {} without the permission it needs, so the agent \
                 is stopped and the job ends",
                clip(&id, NOTICE_NAME_LIMIT)
            );
            events.push(notice(Level::Error, &note));
            let control = self.control.clone();
            tokio::spawn(async move {
                control.stop(STOP_GRACE).await;
            });
        }
        send_all(&sink, events).await;
    }

    async fn request(self: &Arc<Self>, method: &str, id: Value, params: &Value) {
        let Some(session) = params.get("sessionId").and_then(Value::as_str).map(str::to_string)
        else {
            return self.reply_error(id, INVALID_PARAMS, "the request has no session").await;
        };
        match method {
            "session/request_permission" => self.permission(&session, id, params).await,
            "elicitation/create" => self.question(&session, id, params).await,
            "fs/read_text_file" => self.read_file(session, id, params).await,
            // The fork asks for writes after each approved edit, so refusing them quietly keeps
            // the user from being asked twice. Edits are governed by the permission requests.
            "fs/write_text_file" => {
                self.reply_error(id, METHOD_NOT_FOUND, "writing files through the protocol is off")
                    .await
            }
            _ if method.starts_with("terminal/") => {
                let note = format!(
                    "the agent asked for {}; terminals are off",
                    clip(method, NOTICE_NAME_LIMIT)
                );
                self.notice_all(Level::Info, &note).await;
                self.reply_error(id, METHOD_NOT_FOUND, "terminals are off").await;
            }
            _ => {
                let note = format!(
                    "the agent asked for {}, which the backend does not support",
                    clip(method, NOTICE_NAME_LIMIT)
                );
                self.notice_all(Level::Warning, &note).await;
                self.reply_error(id, METHOD_NOT_FOUND, "method not supported").await;
            }
        }
    }

    /// Passes a permission request on to the engine and keeps it open until the engine answers.
    /// The adapter never decides a request by the policy it was opened with: the engine decides
    /// every one, with the stricter of its running and waiting policy.
    async fn permission(&self, session: &str, rpc_id: Value, params: &Value) {
        let Some(RouteView { sink, cwd, .. }) = self.snapshot(session) else {
            return self.reply_error(rpc_id, INVALID_PARAMS, "unknown session").await;
        };
        let key = request_key("permission", &rpc_id);
        let ask = permission::ask_from_permission(key.clone(), params, &cwd);
        let entry = Waiting::Permission {
            session: session.to_string(),
            rpc_id: rpc_id.clone(),
            choices: ask.choices,
            tool_call: ask.tool_call,
        };
        if !self.park(key, entry) {
            return self.reply_error(rpc_id, INTERNAL_ERROR, "too many requests are open").await;
        }
        send_all(&sink, vec![request_event(ask.request)]).await;
    }

    async fn question(&self, session: &str, rpc_id: Value, params: &Value) {
        let Some(RouteView { sink, .. }) = self.snapshot(session) else {
            return self.reply_error(rpc_id, INVALID_PARAMS, "unknown session").await;
        };
        let key = request_key("question", &rpc_id);
        let request = permission::question_from_elicitation(key.clone(), params);
        let entry = Waiting::Question { session: session.to_string(), rpc_id: rpc_id.clone() };
        if !self.park(key, entry) {
            return self.reply_error(rpc_id, INTERNAL_ERROR, "too many requests are open").await;
        }
        send_all(&sink, vec![request_event(request)]).await;
    }

    /// Reads a file for the agent, when the policy allows it. Runs in its own task, because a
    /// request may wait for the user.
    async fn read_file(self: &Arc<Self>, session: String, rpc_id: Value, params: &Value) {
        let Some(view) = self.snapshot(&session) else {
            return self.reply_error(rpc_id, INVALID_PARAMS, "unknown session").await;
        };
        let Some(path) = params.get("path").and_then(Value::as_str).map(str::to_string) else {
            return self.reply_error(rpc_id, INVALID_PARAMS, "the request has no path").await;
        };
        let read = ReadArgs {
            session,
            key: request_key("file", &rpc_id),
            path,
            line: params.get("line").and_then(Value::as_u64),
            limit: params.get("limit").and_then(Value::as_u64),
        };
        let Ok(slot) = self.file_slots.clone().try_acquire_owned() else {
            return self
                .reply_error(rpc_id, INTERNAL_ERROR, "too many file requests at once")
                .await;
        };
        let shared = self.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let outcome = shared.read_checked(&view, &read).await;
            let reply = match outcome {
                Ok(content) => Ok(json!({ "content": content })),
                Err(message) => Err(CallError::Rpc { code: INVALID_PARAMS, message }),
            };
            shared.reply(rpc_id, reply).await;
        });
    }

    /// Reads a file for the agent. A file outside the working folder is refused, as before. Every
    /// file inside goes to the engine, which decides it with the rules of the running and the
    /// waiting policy; a link is resolved first, so a deny rule sees the file it leads to.
    async fn read_checked(&self, view: &RouteView, read: &ReadArgs) -> Result<String, String> {
        let target = view.cwd.join(&read.path);
        let (line, limit) = (read.line, read.limit);
        let named = [target.to_string_lossy().into_owned()];
        if permission::leaves_folder(&view.cwd, Action::Read, &named) {
            return Err("the policy does not allow reading this path".into());
        }
        let (decide, decided) = oneshot::channel();
        let entry = Waiting::File { session: read.session.clone(), decide };
        if !self.park(read.key.clone(), entry) {
            return Err("too many requests are open".into());
        }
        let request = Request {
            id: read.key.clone(),
            kind: RequestKind::Permission,
            title: "Read a file".into(),
            detail: None,
            action: Some(Action::Read),
            target: permission::request_target(&named),
            targets: Some(named.to_vec()),
            options: Vec::new(),
        };
        send_all(&view.sink, vec![request_event(request)]).await;
        let allowed = matches!(decided.await, Ok(true));
        locked(&self.waiting).remove(&read.key);
        if !allowed {
            return Err("reading this path was not allowed".into());
        }
        files::read_inside(&view.cwd, &target, line, limit).await
    }

    /// Answers every open request of a session as cancelled, when the turn is interrupted.
    async fn cancel_open(&self, session: &str) {
        let keys: Vec<String> = locked(&self.waiting)
            .iter()
            .filter(|(_, entry)| entry.session() == session)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let entry = locked(&self.waiting).remove(&key);
            match entry {
                Some(Waiting::Permission { rpc_id, .. }) => {
                    let cancelled = json!({ "outcome": { "outcome": "cancelled" } });
                    self.reply(rpc_id, Ok(cancelled)).await;
                }
                Some(Waiting::Question { rpc_id, .. }) => {
                    self.reply(rpc_id, Ok(json!({ "action": "cancel" }))).await
                }
                Some(Waiting::File { decide, .. }) => {
                    let _ = decide.send(false);
                }
                None => {}
            }
            self.close_request(session, &key, None).await;
        }
    }

    async fn close_request(&self, session: &str, key: &str, answer: Option<Answer>) {
        if let Some(view) = self.snapshot(session) {
            send_all(&view.sink, vec![closed_event(key, answer)]).await;
        }
    }

    /// Stores a request that waits for the user. False when too many are already open.
    fn park(&self, key: String, entry: Waiting) -> bool {
        let mut waiting = locked(&self.waiting);
        if waiting.len() >= MAX_OPEN_REQUESTS {
            return false;
        }
        waiting.insert(key, entry);
        true
    }

    /// Records that the user or a rule allowed this tool call, so that its completion is expected.
    fn allow(&self, session: &str, tool_call: Option<&str>) {
        let Some(id) = tool_call else {
            return;
        };
        if let Some(route) = locked(&self.routes).get_mut(session) {
            route.allowed.insert(id.to_string());
        }
    }

    fn snapshot(&self, session: &str) -> Option<RouteView> {
        locked(&self.routes)
            .get(session)
            .map(|route| RouteView { sink: route.events.clone(), cwd: route.cwd.clone() })
    }

    /// A notice for one session only.
    async fn notice_session(&self, session: &str, level: Level, text: &str) {
        if let Some(RouteView { sink, .. }) = self.snapshot(session) {
            let _ = sink.send(notice(level, text)).await;
        }
    }

    async fn notice_all(&self, level: Level, text: &str) {
        let sinks: Vec<mpsc::Sender<AdapterEvent>> =
            locked(&self.routes).values().map(|route| route.events.clone()).collect();
        for sink in sinks {
            let _ = sink.send(notice(level, text)).await;
        }
    }

    /// The agent ended: every call fails, every open request is dropped, and every session gets
    /// an exit event. The next message to a session starts the agent again.
    async fn finish(&self, code: Option<i32>, stderr: &str) {
        self.alive.store(false, Ordering::SeqCst);
        let pending: Vec<Pending> =
            locked(&self.pending).drain().map(|(_, pending)| pending).collect();
        for pending in pending {
            let _ = pending.reply.send(Err(CallError::Exited));
        }
        locked(&self.waiting).clear();
        let sinks: Vec<mpsc::Sender<AdapterEvent>> =
            locked(&self.routes).drain().map(|(_, route)| route.events).collect();
        let reason = exit_reason(stderr);
        for sink in sinks {
            let body = EventBody::Exit { code, reason: Some(reason.clone()) };
            let _ = sink.send(AdapterEvent::from(body)).await;
        }
    }
}

async fn write_loop(mut stdin: Box<dyn AsyncWrite + Send + Unpin>, mut rx: mpsc::Receiver<Value>) {
    use tokio::io::AsyncWriteExt;
    while let Some(message) = rx.recv().await {
        let mut line = message.to_string();
        line.push('\n');
        if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
            break;
        }
    }
}

async fn read_loop(stdout: Box<dyn AsyncRead + Send + Unpin>, shared: &Arc<Shared>) {
    let mut reader = BufReader::new(stdout);
    loop {
        match lines::read_line(&mut reader, MAX_LINE).await {
            Ok(Some(Line::Text(text))) if text.trim().is_empty() => {}
            Ok(Some(Line::Text(text))) => shared.dispatch(&text).await,
            // A line that cannot be read may have been a permission request or the end of a turn,
            // so nothing after it can be trusted. The loop ends, which ends the process and fails
            // the open turn.
            Ok(Some(Line::TooLong)) => {
                shared
                    .notice_all(
                        Level::Error,
                        "the agent printed a message of more than 16 MiB, which cannot be read, so \
                         the agent was ended",
                    )
                    .await;
                return;
            }
            Ok(None) | Err(_) => return,
        }
    }
}

async fn send_all(sink: &mpsc::Sender<AdapterEvent>, events: Vec<AdapterEvent>) {
    for event in events {
        if sink.send(event).await.is_err() {
            return;
        }
    }
}

fn request_event(request: Request) -> AdapterEvent {
    AdapterEvent::from(EventBody::Request(request))
}

fn closed_event(key: &str, answer: Option<Answer>) -> AdapterEvent {
    AdapterEvent::from(EventBody::RequestClosed { id: key.to_string(), answer })
}

fn notice(level: Level, text: &str) -> AdapterEvent {
    AdapterEvent::from(EventBody::Notice { level, text: text.to_string() })
}

/// The id of a tool call that completed with an effect although no allow answered it, or `None`.
/// Only completion is judged: `opencode acp` sends `in_progress` before it asks, so that status
/// shows nothing. A kind the agent did not give counts as having an effect.
fn unasked_effect(update: &Value, tools: &Tools, allowed: &HashSet<String>) -> Option<String> {
    let kind_of_update = update.get("sessionUpdate").and_then(Value::as_str);
    if !matches!(kind_of_update, Some("tool_call" | "tool_call_update")) {
        return None;
    }
    if update.get("status").and_then(Value::as_str) != Some("completed") {
        return None;
    }
    let id = update.get("toolCallId").and_then(Value::as_str)?;
    let kind = update.get("kind").and_then(Value::as_str).or_else(|| tools.kind_of(id));
    let has_effect = !matches!(kind, Some("read" | "search" | "think"));
    (has_effect && !allowed.contains(id)).then(|| id.to_string())
}

fn request_key(prefix: &str, id: &Value) -> String {
    match id {
        Value::String(text) => format!("{prefix}:{text}"),
        other => format!("{prefix}:{other}"),
    }
}

/// The end of the agent's error output, for the user. Empty output gives a plain sentence.
fn exit_reason(stderr: &str) -> String {
    let tail: String = redact(stderr.trim())
        .chars()
        .rev()
        .take(300)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail.is_empty() { "the agent ended".to_string() } else { format!("the agent ended: {tail}") }
}

/// Maps a failed call to the error the contract uses. A sign-in request is kept apart, because
/// the backend never signs in for the user.
pub(crate) fn to_agent_error(err: CallError, what: &str) -> AgentError {
    match err {
        CallError::Rpc { code: AUTH_REQUIRED, message } => AgentError::SignedOut(format!(
            "{message}. Sign in to the agent in a terminal (run it there and sign in), then start the job again"
        )),
        CallError::Rpc { code, message } => {
            AgentError::Protocol(format!("{what} failed ({code}): {message}"))
        }
        CallError::Exited => AgentError::Exited(format!("the agent ended during {what}")),
        CallError::Timeout => AgentError::Timeout(REQUEST_LIMIT),
    }
}
