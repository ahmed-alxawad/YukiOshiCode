//! The one `codex app-server` that serves every Codex session: it starts the process when needed,
//! routes its messages to the sessions, and restarts it with the sessions resumed.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    ffi::OsString,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, BufReader},
    sync::{Mutex as AsyncMutex, watch},
};
use yukioshi_agent_protocol::{
    AdapterEvent, AgentError, EventBody, ExitInfo, JobState, Level, ProcessSpec, Request,
    SandboxPlan, Spawner,
};

use crate::{
    conn::{Conn, lock},
    events, params,
    policy::check_reported,
    requests,
    route::{self, OpenRequest, Route, Turn},
    wire::{LineRead, MAX_LINE_BYTES, now_millis, preview, read_capped_line},
};

/// Restarts allowed within the window before the backend gives up and tells the sessions.
const RESTART_LIMIT: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(10 * 60);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// How long to wait for the process to end after its output has ended.
const EXIT_WAIT: Duration = Duration::from_secs(5);
const APP_SERVER_ARGS: [&str; 3] = ["app-server", "--listen", "stdio://"];
/// Keys that would make Codex use an API key instead of the user's own sign-in.
const ENV_REMOVE: [&str; 2] = ["OPENAI_API_KEY", "CODEX_API_KEY"];

type BoxedTask = Pin<Box<dyn Future<Output = ()> + Send>>;

/// One app-server process. Its sandbox plan (access, network and the job's endpoint) is fixed for
/// the whole process, so the adapter keeps one hub per project and plan.
/// The answer that declines a request YukiOshi Code does not ask the user about, for the requests
/// whose protocol has one. A permission reply that names no permission grants nothing, and an
/// elicitation that is declined asks for no content.
fn declined(method: &str) -> Option<Value> {
    match method {
        "item/permissions/requestApproval" => Some(json!({"permissions": {}})),
        "mcpServer/elicitation/request" => Some(json!({"action": "decline", "content": null})),
        _ => None,
    }
}

/// What the user sees when a request is declined: what Codex asked for, that YukiOshi Code
/// declined it, and what the user can do about it. The job's access and network are fixed when
/// it starts, so the only way to give more is a new job with the wider setting.
fn declined_note(method: &str, params: &Value) -> String {
    if method != "item/permissions/requestApproval" {
        return format!(
            "codex asked for {method}, which YukiOshi Code cannot answer yet, so it was declined"
        );
    }
    let asked = describe_permissions(&params["permissions"]);
    let reason = match params.get("reason").and_then(Value::as_str) {
        Some(reason) => format!(" Codex gave this reason: {}.", preview(reason, 200)),
        None => String::new(),
    };
    format!(
        "Codex asked for {method}: {asked}.{reason} YukiOshi Code declined it, so Codex gets no \
         extra access for this request. A job's access and network are set when it starts; to \
         allow this, start a new job with the wider access or network setting."
    )
}

/// The permissions a request asks for, in words. Network is named as such; other entries are
/// shown as their redacted, shortened JSON.
fn describe_permissions(permissions: &Value) -> String {
    let Some(map) = permissions.as_object() else {
        return "no details".to_string();
    };
    let parts: Vec<String> = map
        .iter()
        .map(|(key, value)| {
            match (key.as_str(), value.pointer("/enabled").and_then(Value::as_bool)) {
                ("network", Some(true)) => "network access".to_string(),
                _ => format!("{key} {}", preview(&value.to_string(), 160)),
            }
        })
        .collect();
    if parts.is_empty() { "no details".to_string() } else { parts.join(", ") }
}

pub struct Hub {
    spawner: Arc<dyn Spawner>,
    program: PathBuf,
    plan: SandboxPlan,
    rpc_timeout: Duration,
    /// One process start or restart at a time.
    start: AsyncMutex<()>,
    /// Set for good by `shutdown`. A start in progress stops waiting when it becomes true.
    ending: watch::Sender<bool>,
    state: Mutex<HubState>,
}

#[derive(Default)]
struct HubState {
    conn: Option<Arc<Conn>>,
    generation: u64,
    cwd: Option<PathBuf>,
    /// Sessions by the thread id they own.
    routes: HashMap<String, Arc<Route>>,
    /// Subagent threads, whose events and approvals go to the session that started them.
    children: HashMap<String, Child>,
    restarts: VecDeque<Instant>,
}

#[derive(Clone)]
struct Child {
    route: Arc<Route>,
    parent_tool: Option<String>,
}

/// Where the event of one thread goes.
struct Target {
    route: Arc<Route>,
    parent_tool: Option<String>,
    /// The thread is the session's own thread, so its turns are the session's turns.
    own: bool,
}

impl Hub {
    pub fn new(
        spawner: Arc<dyn Spawner>,
        program: PathBuf,
        rpc_timeout: Duration,
        plan: SandboxPlan,
    ) -> Arc<Self> {
        Arc::new(Self {
            spawner,
            program,
            plan,
            rpc_timeout,
            start: AsyncMutex::new(()),
            ending: watch::channel(false).0,
            state: Mutex::new(HubState::default()),
        })
    }

    pub fn rpc_timeout(&self) -> Duration {
        self.rpc_timeout
    }

    /// True once the hub was shut down for good; the adapter then makes a new one.
    pub fn ended(&self) -> bool {
        *self.ending.borrow()
    }

    /// The running process, starting it in `cwd` when there is none.
    pub async fn connection(self: &Arc<Self>, cwd: &Path) -> Result<Arc<Conn>, AgentError> {
        if *self.ending.borrow() {
            return Err(AgentError::Exited("the codex backend was shut down".into()));
        }
        if let Some(conn) = self.running() {
            return Ok(conn);
        }
        let _start = self.start.lock().await;
        if *self.ending.borrow() {
            return Err(AgentError::Exited("the codex backend was shut down".into()));
        }
        if let Some(conn) = self.running() {
            return Ok(conn);
        }
        self.launch(cwd).await
    }

    /// The running process, if there is one. It is missing while a restart is in progress.
    pub fn current_connection(&self) -> Result<Arc<Conn>, AgentError> {
        self.running().ok_or_else(|| {
            AgentError::Exited("codex app-server is restarting; send again in a moment".into())
        })
    }

    fn running(&self) -> Option<Arc<Conn>> {
        lock(&self.state).conn.clone()
    }

    pub fn is_open(&self, thread: &str) -> bool {
        lock(&self.state).routes.contains_key(thread)
    }

    pub fn insert_route(&self, route: Arc<Route>) {
        lock(&self.state).routes.insert(route.thread.clone(), route);
    }

    /// Forgets a session. Its subagents go with it.
    pub fn remove_route(&self, thread: &str) {
        let mut st = lock(&self.state);
        st.routes.remove(thread);
        st.children.retain(|_, child| child.route.thread != thread);
    }

    /// Forgets a session, and stops the process when it belonged to one job's endpoint and no
    /// other session uses it. A job's endpoint is never shared with another job.
    pub fn release(self: &Arc<Self>, thread: &str) {
        self.remove_route(thread);
        let idle = lock(&self.state).routes.is_empty();
        if idle && self.plan.endpoint.is_some() {
            let hub = self.clone();
            tokio::spawn(async move { hub.shutdown().await });
        }
    }

    async fn launch(self: &Arc<Self>, cwd: &Path) -> Result<Arc<Conn>, AgentError> {
        let generation = {
            let mut st = lock(&self.state);
            st.generation += 1;
            st.cwd = Some(cwd.to_path_buf());
            st.generation
        };
        let spec = ProcessSpec {
            program: self.program.clone(),
            args: APP_SERVER_ARGS.iter().map(OsString::from).collect(),
            cwd: cwd.to_path_buf(),
            env_set: BTreeMap::new(),
            env_remove: ENV_REMOVE.iter().map(|name| name.to_string()).collect(),
            env_keep: Vec::new(),
        };
        let io = self
            .spawner
            .spawn_for(spec, &self.plan)
            .await
            .map_err(crate::adapter::not_installed)?;
        let conn = Conn::new(generation, io.control.clone(), io.stdin);
        tokio::spawn(read_loop(self.clone(), conn.clone(), io.stdout));
        // Shutdown must not wait for a start that is stuck in its handshake.
        let mut ending = self.ending.subscribe();
        let handshake = tokio::select! {
            result = self.handshake(&conn) => result,
            _ = ending.wait_for(|ended| *ended) => {
                Err(AgentError::Exited("the codex backend was shut down while starting".into()))
            }
        };
        if let Err(error) = handshake {
            let _ = conn.control.stop(SHUTDOWN_GRACE).await;
            return Err(error);
        }
        lock(&self.state).conn = Some(conn.clone());
        Ok(conn)
    }

    async fn handshake(&self, conn: &Conn) -> Result<(), AgentError> {
        let client =
            json!({"clientInfo": {"name": "yukioshi", "version": env!("CARGO_PKG_VERSION")}});
        conn.call("initialize", client, self.rpc_timeout).await?;
        conn.notify("initialized", json!({})).await
    }

    /// Starts a turn and records its id when the answer arrives. A later answer for an old start is ignored.
    pub async fn start_turn(
        &self,
        route: &Route,
        text: &str,
        start: u64,
    ) -> Result<(), AgentError> {
        let outcome = match self.current_connection() {
            Ok(conn) => {
                let params = params::turn_params(&route.thread, text, &route.config);
                conn.call("turn/start", params, self.rpc_timeout).await
            }
            Err(error) => Err(error),
        };
        let mut st = route.state();
        match outcome {
            Ok(result) => {
                let turn_id = result.pointer("/turn/id").and_then(Value::as_str);
                if let (Turn::Starting(current), Some(id)) = (&st.turn, turn_id)
                    && *current == start
                {
                    st.turn = Turn::Active(id.to_string());
                }
                Ok(())
            }
            Err(error) => {
                if st.turn == Turn::Starting(start) {
                    st.turn = Turn::Idle;
                }
                Err(error)
            }
        }
    }

    /// Sends the messages that waited for a turn, one after another, until one of them starts.
    async fn run_queued(self: Arc<Self>, route: Arc<Route>, mut next: Option<(String, u64)>) {
        while let Some((text, start)) = next.take() {
            if let Err(error) = self.start_turn(&route, &text, start).await {
                let body = EventBody::Notice {
                    level: Level::Error,
                    text: format!("a queued message was not sent: {error}"),
                };
                route.emit(vec![route::event(body, None)]).await;
                next = Route::next_queued(&mut route.state());
            }
        }
    }

    /// Starts the next queued message in the background, so that the reader never waits for it.
    fn start_queued_in_background(
        self: &Arc<Self>,
        route: Arc<Route>,
        next: Option<(String, u64)>,
    ) {
        if next.is_some() {
            tokio::spawn(self.clone().run_queued(route, next));
        }
    }

    pub async fn broadcast_notice(&self, level: Level, text: &str) {
        let routes: Vec<Arc<Route>> = lock(&self.state).routes.values().cloned().collect();
        for route in routes {
            let body = EventBody::Notice { level, text: text.to_string() };
            route.emit(vec![route::event(body, None)]).await;
        }
    }

    async fn on_line(self: &Arc<Self>, conn: &Arc<Conn>, text: &str) {
        let message: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(_) => {
                let note = format!(
                    "codex printed text that is not a message and was ignored: {}",
                    preview(text, 200)
                );
                self.broadcast_notice(Level::Warning, &note).await;
                return;
            }
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let method = message.get("method").and_then(Value::as_str).map(str::to_string);
        match (method, message.get("id").cloned()) {
            (None, Some(id)) => match id.as_u64() {
                Some(number) => conn.complete(number, message),
                None => {
                    self.broadcast_notice(
                        Level::Warning,
                        "codex answered a request that was not sent",
                    )
                    .await
                }
            },
            (Some(method), Some(id)) => self.on_server_request(conn, &method, id, &params).await,
            (Some(method), None) => self.on_notification(&method, &params).await,
            (None, None) => {
                self.broadcast_notice(Level::Warning, "codex sent a message with no method").await
            }
        }
    }

    async fn on_notification(self: &Arc<Self>, method: &str, params: &Value) {
        if method == "thread/started" {
            self.register_child(params);
            return;
        }
        let targets = match thread_of(params) {
            Some(thread) => match self.target(thread) {
                Some(target) => vec![target],
                None => return,
            },
            None => self.own_targets(),
        };
        for target in targets {
            self.deliver(&target, method, params).await;
        }
    }

    async fn deliver(self: &Arc<Self>, target: &Target, method: &str, params: &Value) {
        match method {
            "turn/started" => {
                if target.own {
                    target.route.state().turn_started = true;
                    self.turn_started(target, params).await;
                }
                return;
            }
            "turn/completed" => {
                if target.own {
                    self.turn_completed(target, params).await;
                }
                return;
            }
            "serverRequest/resolved" => {
                self.request_resolved(target, params).await;
                return;
            }
            "item/started" => remember_item(target, params),
            "thread/tokenUsage/updated" => {
                if target.own && target.route.state().turn_started {
                    Self::count_call(target, params).await;
                }
                return;
            }
            _ => {}
        }
        let events = events::notification(method, params, now_millis());
        emit_bodies(target, events).await;
    }

    /// Adds one model call to what the session used, and reports the new running total.
    async fn count_call(target: &Target, params: &Value) {
        let Some(call) = events::call_usage(params) else {
            return;
        };
        let total = {
            let mut st = target.route.state();
            st.usage = st.usage + call;
            st.usage
        };
        emit_bodies(target, vec![EventBody::Tokens(total)]).await;
    }

    async fn turn_started(&self, target: &Target, params: &Value) {
        let Some(turn_id) = params.pointer("/turn/id").and_then(Value::as_str) else {
            return;
        };
        target.route.state().turn = Turn::Active(turn_id.to_string());
        emit_bodies(target, vec![EventBody::State { state: JobState::Working }]).await;
    }

    async fn turn_completed(self: &Arc<Self>, target: &Target, params: &Value) {
        let Some(turn) = params.get("turn") else {
            return;
        };
        let (matched, closed, next) = {
            let mut st = target.route.state();
            let matched = Route::turn_ended(&mut st, turn.get("id").and_then(Value::as_str));
            let closed = if matched { route::close_open_requests(&mut st) } else { Vec::new() };
            (matched, closed, Route::next_queued(&mut st))
        };
        target.route.emit(closed).await;
        if matched {
            let mut body = events::turn_end(turn);
            if target.route.config.output_schema.is_some() {
                body = events::with_structured(body, turn);
            }
            emit_bodies(target, vec![body]).await;
        }
        self.start_queued_in_background(target.route.clone(), next);
    }

    async fn request_resolved(&self, target: &Target, params: &Value) {
        let Some(server_id) = params.get("requestId") else {
            return;
        };
        let closed = {
            let mut st = target.route.state();
            let key = st
                .open
                .iter()
                .find(|(_, open)| &open.server_id == server_id)
                .map(|(key, _)| key.clone());
            key.and_then(|key| st.open.remove(&key).map(|_| key))
        };
        if let Some(id) = closed {
            emit_bodies(target, vec![EventBody::RequestClosed { id, answer: None }]).await;
        }
    }

    fn register_child(&self, params: &Value) {
        let Some(thread) = params.pointer("/thread/id").and_then(Value::as_str) else {
            return;
        };
        let Some(parent) = params.pointer("/thread/parentThreadId").and_then(Value::as_str) else {
            return;
        };
        let mut st = lock(&self.state);
        let Some(route) = st.routes.get(parent).cloned() else {
            return;
        };
        let parent_tool = route.state().collab.clone();
        st.children.insert(thread.to_string(), Child { route, parent_tool });
    }

    fn target(&self, thread: &str) -> Option<Target> {
        let st = lock(&self.state);
        if let Some(route) = st.routes.get(thread) {
            return Some(Target { route: route.clone(), parent_tool: None, own: true });
        }
        st.children.get(thread).map(|child| Target {
            route: child.route.clone(),
            parent_tool: child.parent_tool.clone(),
            own: false,
        })
    }

    fn own_targets(&self) -> Vec<Target> {
        lock(&self.state)
            .routes
            .values()
            .map(|route| Target { route: route.clone(), parent_tool: None, own: true })
            .collect()
    }

    async fn on_server_request(
        self: &Arc<Self>,
        conn: &Arc<Conn>,
        method: &str,
        id: Value,
        params: &Value,
    ) {
        let Some(target) = thread_of(params).and_then(|thread| self.target(thread)) else {
            conn.reply_error(id, "unknown thread");
            return;
        };
        let key = format!("{}:{}", conn.generation, id_key(&id));
        let request = match method {
            "item/commandExecution/requestApproval" => requests::command_approval(&key, params),
            "item/fileChange/requestApproval" => {
                let files = file_change_files(&target, params);
                requests::file_change_approval(&key, params, &files)
            }
            _ => {
                // Codex waits for an answer, so a request nobody can answer gets the answer that
                // grants nothing where the protocol has one, and a refusal otherwise.
                let note = match declined(method) {
                    Some(result) => {
                        conn.reply(id, result);
                        declined_note(method, params)
                    }
                    None => {
                        conn.reply_error(id, "YukiOshi Code does not answer this request");
                        format!("codex asked for {method}, which YukiOshi Code does not answer yet")
                    }
                };
                emit_bodies(&target, vec![EventBody::Notice { level: Level::Warning, text: note }])
                    .await;
                return;
            }
        };
        decide_permission(&target, id, request).await;
    }

    /// Tells the sessions that their process ended, then restarts it in the background.
    pub async fn on_connection_lost(self: &Arc<Self>, lost: Arc<Conn>, reason: String) {
        lost.fail_pending();
        let Some((routes, cwd, allowed)) = self.take_lost(&lost) else {
            return;
        };
        // A session whose turn was running ends with the exit, so the engine starts it again and
        // sends the turn again. Idle sessions are resumed in the restarted process as before.
        let mut idle = Vec::new();
        for route in routes {
            let (mut events, was_open) = route.lost();
            if was_open {
                self.remove_route(&route.thread);
                events.push(route::event(exit_body(reason.clone()), None));
            } else {
                idle.push(route.clone());
            }
            route.emit(events).await;
        }
        if idle.is_empty() {
            return;
        }
        // Spawned, so that the reader of the dead process does not wait for the new one.
        tokio::spawn(self.clone().restart(idle, cwd, allowed, reason));
    }

    /// Boxed, so that the spawned restart and the reader that starts it do not form a cycle of future types.
    fn restart(
        self: Arc<Self>,
        routes: Vec<Arc<Route>>,
        cwd: Option<PathBuf>,
        allowed: bool,
        reason: String,
    ) -> BoxedTask {
        Box::pin(async move { self.restart_now(routes, cwd, allowed, reason).await })
    }

    async fn restart_now(
        self: Arc<Self>,
        routes: Vec<Arc<Route>>,
        cwd: Option<PathBuf>,
        allowed: bool,
        reason: String,
    ) {
        let _start = self.start.lock().await;
        let conn = match (self.running(), cwd.filter(|_| allowed)) {
            // A call that came in while the process was down has started a new one already.
            (Some(conn), _) => conn,
            (None, Some(cwd)) => match self.launch(&cwd).await {
                Ok(conn) => conn,
                Err(error) => {
                    self.give_up(routes, &format!("{reason}; the restart failed: {error}")).await;
                    return;
                }
            },
            (None, None) => {
                self.give_up(routes, &format!("{reason}; it was not restarted")).await;
                return;
            }
        };
        self.resume_all(&conn, routes).await;
    }

    /// Forgets the process. Returns its sessions, the folder to restart in, and whether a restart is allowed.
    fn take_lost(&self, lost: &Arc<Conn>) -> Option<(Vec<Arc<Route>>, Option<PathBuf>, bool)> {
        let mut st = lock(&self.state);
        if !st.conn.as_ref().is_some_and(|current| Arc::ptr_eq(current, lost)) {
            return None;
        }
        st.conn = None;
        st.children.clear();
        let now = Instant::now();
        st.restarts.retain(|at| now.duration_since(*at) < RESTART_WINDOW);
        let allowed = st.restarts.len() < RESTART_LIMIT;
        if allowed {
            st.restarts.push_back(now);
        }
        let routes = st.routes.values().cloned().collect();
        Some((routes, st.cwd.clone(), allowed))
    }

    async fn resume_all(self: &Arc<Self>, conn: &Arc<Conn>, routes: Vec<Arc<Route>>) {
        for route in routes {
            match self.resume(conn, &route).await {
                Ok(()) => {
                    let note = "codex app-server restarted; this session was resumed".to_string();
                    route
                        .emit(vec![route::event(
                            EventBody::Notice { level: Level::Info, text: note },
                            None,
                        )])
                        .await;
                    self.start_queued_in_background(
                        route.clone(),
                        Route::next_queued(&mut route.state()),
                    );
                }
                Err(error) => {
                    self.remove_route(&route.thread);
                    let reason = format!("the session could not be resumed: {error}");
                    route.emit(vec![route::event(exit_body(reason), None)]).await;
                }
            }
        }
    }

    async fn resume(&self, conn: &Conn, route: &Route) -> Result<(), AgentError> {
        let params = params::resume_params(&route.thread, &route.config);
        let result = conn.call("thread/resume", params, self.rpc_timeout).await?;
        check_reported(&route.config.settings, result.get("approvalPolicy"), result.get("sandbox"))
            .map_err(AgentError::Protocol)
    }

    async fn give_up(&self, routes: Vec<Arc<Route>>, reason: &str) {
        for route in routes {
            self.remove_route(&route.thread);
            let (mut events, was_open) = route.lost();
            if was_open {
                events.push(route::failed_turn(reason));
            }
            events.push(route::event(exit_body(reason.to_string()), None));
            route.emit(events).await;
        }
    }

    /// Ends the process for good. Its sessions get an exit and nothing is restarted.
    pub async fn shutdown(&self) {
        self.ending.send_replace(true);
        let _start = self.start.lock().await;
        let (conn, routes) = {
            let mut st = lock(&self.state);
            let conn = st.conn.take();
            st.children.clear();
            let routes: Vec<Arc<Route>> = st.routes.drain().map(|(_, route)| route).collect();
            (conn, routes)
        };
        if let Some(conn) = conn {
            conn.fail_pending();
            let _ = conn.control.stop(SHUTDOWN_GRACE).await;
        }
        for route in routes {
            let (mut events, was_open) = route.lost();
            if was_open {
                events.push(route::failed_turn("codex app-server was shut down"));
            }
            events.push(route::event(exit_body("shut down".into()), None));
            route.emit(events).await;
        }
    }
}

fn exit_body(reason: String) -> EventBody {
    EventBody::Exit { code: None, reason: Some(reason) }
}

async fn emit_bodies(target: &Target, bodies: Vec<EventBody>) {
    let events: Vec<AdapterEvent> =
        bodies.into_iter().map(|body| route::event(body, target.parent_tool.clone())).collect();
    target.route.emit(events).await;
}

fn remember_item(target: &Target, params: &Value) {
    let Some(item) = params.get("item") else {
        return;
    };
    let Some(id) = item.get("id").and_then(Value::as_str) else {
        return;
    };
    let mut st = target.route.state();
    match item.get("type").and_then(Value::as_str) {
        Some("fileChange") => Route::remember_files(&mut st, id, requests::file_change_paths(item)),
        Some("collabAgentToolCall") if target.own => st.collab = Some(id.to_string()),
        _ => {}
    }
}

fn file_change_files(target: &Target, params: &Value) -> Vec<PathBuf> {
    let item_id = params.get("itemId").and_then(Value::as_str).unwrap_or_default();
    let st = target.route.state();
    Route::files_of(&st, item_id).unwrap_or_default()
}

/// Keeps a permission request open until the engine answers it. The engine decides every request
/// with the stricter of the running and the waiting policy, so this adapter never answers one by
/// itself, whatever policy it was opened with.
async fn decide_permission(target: &Target, id: Value, request: Request) {
    let key = request.id.clone();
    let open = OpenRequest { server_id: id, parent_tool: target.parent_tool.clone() };
    target.route.state().open.insert(key, open);
    emit_bodies(target, vec![EventBody::Request(request)]).await;
}

/// Reads the output of one process until it ends, then tells the hub. Boxed for the same reason as `restart`.
fn read_loop(
    hub: Arc<Hub>,
    conn: Arc<Conn>,
    stdout: Box<dyn AsyncRead + Send + Unpin>,
) -> BoxedTask {
    Box::pin(async move { read_output(hub, conn, stdout).await })
}

async fn read_output(hub: Arc<Hub>, conn: Arc<Conn>, stdout: Box<dyn AsyncRead + Send + Unpin>) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        match read_capped_line(&mut reader, &mut line, MAX_LINE_BYTES).await {
            Ok(LineRead::Line) => hub.on_line(&conn, &String::from_utf8_lossy(&line)).await,
            // A line that cannot be read may have been the answer the open turn waits for, so the
            // process is ended and the turns fail, as after a crash.
            Ok(LineRead::TooLong) => {
                let reason = format!(
                    "codex printed a line longer than {MAX_LINE_BYTES} bytes, which cannot be read; \
                     the app-server was ended"
                );
                conn.control.stop(SHUTDOWN_GRACE).await;
                hub.on_connection_lost(conn, reason).await;
                return;
            }
            Ok(LineRead::Eof) | Err(_) => break,
        }
    }
    let exit = tokio::time::timeout(EXIT_WAIT, conn.control.wait()).await.unwrap_or_default();
    let reason = describe_exit(&exit, &conn.control.stderr_tail());
    hub.on_connection_lost(conn, reason).await;
}

fn describe_exit(exit: &ExitInfo, stderr: &str) -> String {
    let code = match (exit.code, exit.signal) {
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(signal)) => format!("signal {signal}"),
        (None, None) => "no exit code".into(),
    };
    let tail = stderr.trim();
    if tail.is_empty() {
        format!("codex app-server ended ({code})")
    } else {
        format!("codex app-server ended ({code}): {}", preview(tail, 300))
    }
}

fn thread_of(params: &Value) -> Option<&str> {
    params.get("threadId").or_else(|| params.pointer("/thread/id")).and_then(Value::as_str)
}

/// The id a server request was sent with, as text, whatever its JSON type.
fn id_key(id: &Value) -> String {
    match id {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::{
        io::{AsyncBufReadExt, BufReader, duplex},
        sync::{Notify, watch},
    };
    use yukioshi_agent_protocol::{ChildControl, ChildIo};

    use super::*;

    /// What codex printed to stderr can hold a secret, so the reason shown for an exit masks it.
    #[test]
    fn the_exit_reason_masks_a_secret_in_stderr() {
        let exit = ExitInfo { code: Some(1), signal: None };
        let reason = describe_exit(&exit, "login failed for token ghp_abcdefghijklmnop1234");
        assert!(!reason.contains("abcdefghijklmnop1234"), "{reason}");
        assert!(reason.contains("login failed"), "{reason}");
    }

    struct HangingSpawner {
        spawns: Arc<AtomicUsize>,
        stopped: Arc<AtomicBool>,
        spawned: Arc<Notify>,
        init_seen: Arc<Notify>,
    }

    #[async_trait]
    impl Spawner for HangingSpawner {
        async fn spawn(&self, _spec: ProcessSpec) -> Result<ChildIo, AgentError> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            self.spawned.notify_one();
            let (client_in, child_in) = duplex(1 << 16);
            let (child_out, client_out) = duplex(1 << 16);
            let (exit_tx, exit_rx) = watch::channel(None);
            let kill = Arc::new(Notify::new());
            let kill_wait = kill.clone();
            let init_seen = self.init_seen.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(child_in);
                let mut line = String::new();
                tokio::select! {
                    _ = reader.read_line(&mut line) => {
                        init_seen.notify_one();
                        kill_wait.notified().await;
                    }
                    _ = kill_wait.notified() => {}
                }
                drop(child_out);
                let _ = exit_tx.send(Some(ExitInfo { code: Some(0), signal: None }));
            });
            Ok(ChildIo {
                stdin: Box::new(client_in),
                stdout: Box::new(client_out),
                control: Arc::new(HangingChild {
                    stopped: self.stopped.clone(),
                    kill,
                    exit: exit_rx,
                }),
            })
        }
    }

    struct HangingChild {
        stopped: Arc<AtomicBool>,
        kill: Arc<Notify>,
        exit: watch::Receiver<Option<ExitInfo>>,
    }

    #[async_trait]
    impl ChildControl for HangingChild {
        fn pid(&self) -> Option<u32> {
            None
        }

        fn stderr_tail(&self) -> String {
            String::new()
        }

        async fn wait(&self) -> ExitInfo {
            let mut exit = self.exit.clone();
            match exit.wait_for(Option::is_some).await {
                Ok(info) => info.clone().unwrap_or_default(),
                Err(_) => ExitInfo::default(),
            }
        }

        async fn stop(&self, _grace: Duration) -> ExitInfo {
            self.stopped.store(true, Ordering::SeqCst);
            self.kill.notify_one();
            self.wait().await
        }
    }

    #[tokio::test]
    async fn shutdown_interrupts_a_starting_server_and_stops_its_process() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let stopped = Arc::new(AtomicBool::new(false));
        let spawned = Arc::new(Notify::new());
        let init_seen = Arc::new(Notify::new());
        let spawner = Arc::new(HangingSpawner {
            spawns: spawns.clone(),
            stopped: stopped.clone(),
            spawned: spawned.clone(),
            init_seen: init_seen.clone(),
        });
        let plan = SandboxPlan::of_job(
            yukioshi_agent_protocol::AgentKind::Codex,
            &Default::default(),
            None,
            yukioshi_agent_protocol::Isolation::Sandbox,
        );
        let hub = Hub::new(spawner, PathBuf::from("/fake/codex"), Duration::from_secs(10), plan);
        let cwd = PathBuf::from("/work/session");

        let hub_for_conn = hub.clone();
        let cwd_for_conn = cwd.clone();
        let conn_task = tokio::spawn(async move { hub_for_conn.connection(&cwd_for_conn).await });

        tokio::time::timeout(Duration::from_secs(2), spawned.notified())
            .await
            .expect("spawner.spawn should be called");
        tokio::time::timeout(Duration::from_secs(2), init_seen.notified())
            .await
            .expect("initialize request should be sent");

        tokio::time::timeout(Duration::from_millis(500), hub.shutdown())
            .await
            .expect("shutdown should interrupt an in-flight start within 500ms");

        let conn_result = tokio::time::timeout(Duration::from_millis(500), conn_task)
            .await
            .expect("connection task should finish promptly after shutdown")
            .expect("connection task should not panic");
        assert!(conn_result.is_err(), "connection() must fail when interrupted by shutdown");
        assert!(stopped.load(Ordering::SeqCst), "ChildControl::stop must be called");

        let after = tokio::time::timeout(Duration::from_millis(500), hub.connection(&cwd))
            .await
            .expect("connection() after shutdown should fail immediately");
        assert!(after.is_err(), "connection() after shutdown must fail");
        assert_eq!(
            spawns.load(Ordering::SeqCst),
            1,
            "shutdown must prevent spawning another child"
        );
    }
}
