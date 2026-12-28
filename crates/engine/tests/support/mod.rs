//! Stand-ins for the parts the engine is built from.
#![allow(dead_code, reason = "each test file uses a part of this")]

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use yukioshi_agent_engine::{Clock, Engine, InTerminal, MAX_RUNNING, Parts};
use yukioshi_agent_protocol::*;

pub const PATIENCE: Duration = Duration::from_secs(5);
pub const MINUTE: Millis = 60_000;
const DAY: Millis = 24 * 60 * MINUTE;

pub async fn soon<T>(future: impl Future<Output = T>) -> T {
    timeout(PATIENCE, future).await.expect("nothing happened in time")
}

/// The wall clock, which a test can set, and the running time, which only passing time moves.
pub struct ManualClock(AtomicU64, AtomicU64);

impl Clock for ManualClock {
    fn now(&self) -> Millis {
        self.0.load(Ordering::SeqCst)
    }

    fn running(&self) -> Millis {
        self.1.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
pub struct MemStore {
    jobs: Mutex<Vec<JobRecord>>,
    events: Mutex<Vec<Event>>,
    sessions: Mutex<Vec<SessionMemory>>,
    pub fail_saves: Mutex<bool>,
    /// The job whose log cannot be read.
    pub damaged: Mutex<Option<JobId>>,
    /// How many sweeps the engine asked for.
    pub sweeps: Mutex<u64>,
    /// The saved pause state of the job queue.
    pub queue: Mutex<bool>,
    /// The saved pause state cannot be read.
    pub queue_damaged: Mutex<bool>,
    /// What the last sweep saved.
    pub sweep_mark: Mutex<Option<SweepMark>>,
    /// The usage notices already sent.
    pub notices: Mutex<Vec<String>>,
    /// The job costs kept.
    pub costs: Mutex<Vec<JobCost>>,
}

impl Store for MemStore {
    /// Stands for the store's masking: a secret in a text is replaced.
    fn masked_text(&self, text: &str) -> String {
        text.replace("hunter2", "[REDACTED]")
    }

    fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
        let seq = self.events.lock().unwrap().last().map_or(0, |event| event.seq);
        Ok((self.jobs.lock().unwrap().clone(), seq))
    }

    fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
        if *self.fail_saves.lock().unwrap() {
            return Err(StoreError::Io(std::io::Error::other("the disk is full")));
        }
        let mut jobs = self.jobs.lock().unwrap();
        match jobs.iter_mut().find(|job| job.info.id == record.info.id) {
            Some(job) => *job = record.clone(),
            None => jobs.push(record.clone()),
        }
        Ok(())
    }

    fn append(&self, event: &Event) -> Result<(), StoreError> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }

    fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError> {
        if self.damaged.lock().unwrap().as_deref() == Some(job) {
            return Err(StoreError::Io(std::io::Error::other("damaged")));
        }
        let events = self.events.lock().unwrap();
        let found = events.iter().filter(|event| event.job == job && event.seq > after);
        Ok(found.take(limit).cloned().collect())
    }

    fn sweep_mark(&self) -> Result<Option<SweepMark>, StoreError> {
        Ok(*self.sweep_mark.lock().unwrap())
    }

    fn save_sweep_mark(&self, mark: SweepMark) -> Result<(), StoreError> {
        *self.sweep_mark.lock().unwrap() = Some(mark);
        Ok(())
    }

    /// Deletes the finished jobs that are older than the retention allows, as the store does.
    fn sweep(&self, keep: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError> {
        *self.sweeps.lock().unwrap() += 1;
        let cutoff = now.saturating_sub(u64::from(keep.finished_days) * DAY);
        let mut jobs = self.jobs.lock().unwrap();
        let doomed: Vec<JobId> = jobs
            .iter()
            .filter(|job| job.info.state.is_final() && job.info.updated < cutoff)
            .map(|job| job.info.id.clone())
            .collect();
        jobs.retain(|job| !doomed.contains(&job.info.id));
        Ok(doomed)
    }

    fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
        Ok(self.sessions.lock().unwrap().clone())
    }

    fn usage_notices(&self) -> Result<Vec<String>, StoreError> {
        Ok(self.notices.lock().unwrap().clone())
    }

    fn usage_costs(&self) -> Result<Vec<JobCost>, StoreError> {
        Ok(self.costs.lock().unwrap().clone())
    }

    fn save_usage_costs(&self, costs: &[JobCost]) -> Result<(), StoreError> {
        *self.costs.lock().unwrap() = costs.to_vec();
        Ok(())
    }

    fn save_usage_notices(&self, keys: &[String]) -> Result<(), StoreError> {
        if *self.fail_saves.lock().unwrap() {
            return Err(StoreError::Io(std::io::Error::other("the disk is full")));
        }
        *self.notices.lock().unwrap() = keys.to_vec();
        Ok(())
    }

    fn queue_paused(&self) -> Result<bool, StoreError> {
        if *self.queue_damaged.lock().unwrap() {
            let path = PathBuf::from("queue.json");
            return Err(StoreError::Damaged { path, reason: "cut off".into() });
        }
        Ok(*self.queue.lock().unwrap())
    }

    fn save_queue_paused(&self, paused: bool) -> Result<(), StoreError> {
        if *self.fail_saves.lock().unwrap() {
            return Err(StoreError::Io(std::io::Error::other("the disk is full")));
        }
        *self.queue.lock().unwrap() = paused;
        *self.queue_damaged.lock().unwrap() = false;
        Ok(())
    }

    fn save_sessions(&self, sessions: &[SessionMemory]) -> Result<(), StoreError> {
        *self.sessions.lock().unwrap() = sessions.to_vec();
        Ok(())
    }
}

#[derive(Debug)]
pub enum Said {
    Send(String, SendMode),
    Answer(String, Decision),
    Interrupt,
    Close,
}

/// One session, as the test sees it.
pub struct Agent {
    pub spec: SessionSpec,
    /// Makes `interrupt` never return.
    pub hangs: Arc<AtomicBool>,
    events: mpsc::Sender<AdapterEvent>,
    said: mpsc::UnboundedReceiver<Said>,
}

impl Agent {
    pub async fn emit(&self, body: EventBody) {
        soon(self.events.send(body.into())).await.expect("the engine stopped listening");
    }

    pub async fn said(&mut self) -> Said {
        soon(self.said.recv()).await.expect("the session is gone")
    }

    /// What the engine sent to the agent within the time given, if anything.
    pub async fn heard_within(&mut self, patience: Duration) -> Option<Said> {
        timeout(patience, self.said.recv()).await.ok().flatten()
    }

    /// The next text sent to the agent.
    pub async fn told(&mut self) -> String {
        match self.said().await {
            Said::Send(text, _) => text,
            other => panic!("expected a message, got {other:?}"),
        }
    }

    /// Whether the session has been closed by now.
    pub fn was_closed(&mut self) -> bool {
        std::iter::from_fn(|| self.said.try_recv().ok()).any(|said| matches!(said, Said::Close))
    }

    pub async fn closed(&mut self) {
        loop {
            if matches!(self.said().await, Said::Close) {
                return;
            }
        }
    }

    pub async fn turn_end(&self, outcome: Outcome, resets_at: Option<Millis>) {
        let end = TurnEnd { outcome, structured: None, error: None, resets_at };
        self.emit(EventBody::TurnEnd(end)).await;
    }

    pub async fn ask(&self, id: &str, command: &str) {
        self.emit(EventBody::Request(Request {
            id: id.into(),
            kind: RequestKind::Permission,
            title: "run a command".into(),
            detail: None,
            action: Some(Action::Command),
            target: Some(command.into()),
            targets: None,
            options: Vec::new(),
        }))
        .await;
    }

    /// Asks to change a file, named as the agent writes it.
    pub async fn ask_edit(&self, id: &str, path: &str) {
        self.emit(EventBody::Request(Request {
            id: id.into(),
            kind: RequestKind::Permission,
            title: "edit a file".into(),
            detail: None,
            action: Some(Action::Edit),
            target: Some(path.into()),
            targets: None,
            options: Vec::new(),
        }))
        .await;
    }
}

pub struct FakeAdapter {
    opened: mpsc::UnboundedSender<Agent>,
    pub fail_open: Mutex<Vec<AgentError>>,
    /// What `list_sessions` answers; without it the agent has no list.
    pub listed: Mutex<Option<Vec<SessionSummary>>>,
    /// What `usage` reports; without it the usage is unknown.
    pub usage: Mutex<Option<UsageReport>>,
    /// How many times `usage` was invoked.
    pub usage_calls: AtomicU64,
    /// How many times `probe` was invoked.
    pub probe_calls: AtomicU64,
    /// Makes new sessions refuse approvals for the whole session.
    pub once_only: AtomicBool,
    /// Makes `usage` never return.
    pub silent_usage: AtomicBool,
    /// Makes the next `usage` crash.
    pub crash_usage: AtomicBool,
    /// Holds `usage` back until the sender publishes `true` or is dropped.
    pub slow_usage: Mutex<Option<watch::Receiver<bool>>>,
    /// Holds the next `open` back until the sender is used or dropped.
    pub slow_open: Mutex<Option<oneshot::Receiver<()>>>,
    native: AtomicU64,
    /// Makes the sessions report no native session id, as an adapter may.
    pub no_native_id: AtomicBool,
    /// Makes the sessions take a text and never confirm it: the agent got it, the backend did not
    /// hear so. Read at each send.
    pub hold_confirm: Arc<AtomicBool>,
}

struct FakeSession {
    id: String,
    said: mpsc::UnboundedSender<Said>,
    hangs: Arc<AtomicBool>,
    once_only: bool,
    reports_id: bool,
    /// Kept so that the channel stays open while the session does.
    _events: mpsc::Sender<AdapterEvent>,
    hold_confirm: Arc<AtomicBool>,
}

#[async_trait]
impl Adapter for FakeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    async fn probe(&self) -> Result<AgentInfo, AgentError> {
        self.probe_calls.fetch_add(1, Ordering::SeqCst);
        Ok(AgentInfo {
            kind: AgentKind::Claude,
            program: None,
            version: Some("1".into()),
            models: Vec::new(),
            abilities: Abilities::default(),
            problem: None,
        })
    }

    async fn list_sessions(&self, _: &std::path::Path) -> Result<Vec<SessionSummary>, AgentError> {
        match self.listed.lock().unwrap().clone() {
            Some(sessions) => Ok(sessions),
            None => Err(AgentError::Unsupported("listing sessions")),
        }
    }

    async fn open(
        &self,
        spec: SessionSpec,
        events: mpsc::Sender<AdapterEvent>,
    ) -> Result<Box<dyn Session>, AgentError> {
        if let Some(error) = self.fail_open.lock().unwrap().pop() {
            return Err(error);
        }
        let gate = self.slow_open.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let number = self.native.fetch_add(1, Ordering::SeqCst);
        // Like Claude Code: a plain resume of a session that may be open elsewhere is a copy, and
        // a fork is always a copy; a take-over keeps the id.
        let in_use = self.listed.lock().unwrap().as_ref().is_some_and(|sessions| {
            sessions.iter().any(|s| Some(&s.id) == spec.resume.as_ref() && s.possibly_in_use)
        });
        let copy = match spec.resume_as {
            ResumeAs::Fork => true,
            ResumeAs::Plain => in_use,
            ResumeAs::TakeOver => false,
        };
        let id = match &spec.resume {
            Some(resume) if copy => format!("{resume}-copy-{number}"),
            Some(resume) => resume.clone(),
            None => format!("native-{number}"),
        };
        let (said, heard) = mpsc::unbounded_channel();
        let hangs = Arc::new(AtomicBool::new(false));
        let agent = Agent { spec, hangs: hangs.clone(), events: events.clone(), said: heard };
        self.opened.send(agent).ok();
        let once_only = self.once_only.load(Ordering::SeqCst);
        let reports_id = !self.no_native_id.load(Ordering::SeqCst);
        let hold_confirm = self.hold_confirm.clone();
        Ok(Box::new(FakeSession {
            id,
            said,
            hangs,
            once_only,
            reports_id,
            _events: events,
            hold_confirm,
        }))
    }

    async fn usage(&self) -> Result<UsageReport, AgentError> {
        self.usage_calls.fetch_add(1, Ordering::SeqCst);
        assert!(!self.crash_usage.swap(false, Ordering::SeqCst), "the usage check crashes");
        if self.silent_usage.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let gate = self.slow_usage.lock().unwrap().clone();
        if let Some(mut gate) = gate {
            let _ = gate.wait_for(|ready| *ready).await;
        }
        self.usage.lock().unwrap().clone().ok_or(AgentError::Unsupported("usage"))
    }

    async fn shutdown(&self) {}
}

#[async_trait]
impl Session for FakeSession {
    fn native_session_id(&self) -> Option<String> {
        self.reports_id.then(|| self.id.clone())
    }

    async fn send(&self, text: &str, mode: SendMode) -> Result<(), AgentError> {
        self.said.send(Said::Send(text.into(), mode)).ok();
        if self.hold_confirm.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(())
    }

    async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), AgentError> {
        if self.once_only && answer.scope == Scope::Session {
            return Err(AgentError::Unsupported("session approvals"));
        }
        self.said.send(Said::Answer(request_id.into(), answer.decision)).ok();
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        self.said.send(Said::Interrupt).ok();
        if self.hangs.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(())
    }

    async fn close(&self, _: Duration) -> Result<(), AgentError> {
        self.said.send(Said::Close).ok();
        Ok(())
    }
}

struct FirstPlanner {
    last_usage: Arc<Mutex<Vec<UsageReport>>>,
}

impl Planner for FirstPlanner {
    fn plan(
        &self,
        _: &PlanRequest,
        agents: &[AgentInfo],
        usage: &[UsageReport],
        _: Millis,
    ) -> Result<Plan, String> {
        *self.last_usage.lock().unwrap() = usage.to_vec();
        let agent = agents.first().ok_or("no agent is installed")?.kind;
        Ok(Plan { agent, model: None, effort: None, reason: "first".into(), others: Vec::new() })
    }
}

pub struct Harness {
    pub engine: Arc<Engine>,
    pub adapter: Arc<FakeAdapter>,
    pub store: Arc<MemStore>,
    pub clock: Arc<ManualClock>,
    pub folder: Arc<tempfile::TempDir>,
    /// Whether a terminal has the agent session open.
    pub terminal_open: Arc<AtomicBool>,
    /// The terminals' handler: `terminal.*` calls go to it.
    pub gate: Arc<GateTerminals>,
    last_plan_usage: Arc<Mutex<Vec<UsageReport>>>,
    agents: mpsc::UnboundedReceiver<Agent>,
    max_running: usize,
    isolation_floor: Isolation,
}

/// Stands for the terminals: every session is in one while `open` is set.
struct FakeTerminals {
    open: Arc<AtomicBool>,
}

#[async_trait]
impl InTerminal for FakeTerminals {
    async fn holds(&self, _session: &str) -> Result<bool, RpcError> {
        Ok(self.open.load(Ordering::SeqCst))
    }
}

/// Stands for the terminals' own handler. Each `terminal.open` answers at once, except one that
/// `gate` is set for: it reports that it started, and answers when the test sends the go. A
/// terminal that answers has the session, which is what `record` tells the terminals.
#[derive(Default)]
pub struct GateTerminals {
    pub gate: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    record: Arc<AtomicBool>,
}

#[async_trait]
impl Handler for GateTerminals {
    async fn call(&self, _: &Peer, method: &str, _params: Value) -> Result<Reply, RpcError> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((started, go)) = gate {
            let _ = started.send(());
            let _ = go.await;
        }
        if method == "terminal.open" {
            self.record.store(true, Ordering::SeqCst);
        }
        Ok(Reply::Value(json!({})))
    }
}

/// A git program that reads no user settings: it runs with a private HOME and without the global
/// and system config files, so a test never reads the real HOME. Elsewhere it is plain `git`.
#[cfg(unix)]
fn private_git(folder: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let home = folder.join("git-home");
    std::fs::create_dir_all(&home).unwrap();
    let script = folder.join("git-wrapper.sh");
    let body = format!(
        "#!/bin/sh\nHOME='{}'\nGIT_CONFIG_GLOBAL=/dev/null\nGIT_CONFIG_NOSYSTEM=1\n\
         export HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM\nexec git \"$@\"\n",
        home.display()
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(not(unix))]
fn private_git(_folder: &std::path::Path) -> PathBuf {
    PathBuf::from("git")
}

impl Harness {
    pub async fn new() -> Self {
        Self::with_limit(MAX_RUNNING).await
    }

    /// A backend that runs at most `max_running` jobs at once.
    pub async fn with_limit(max_running: usize) -> Self {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000_000), AtomicU64::new(0)));
        let folder = Arc::new(tempfile::tempdir().unwrap());
        Self::with(
            Arc::default(),
            clock,
            folder,
            Arc::new(AtomicBool::new(false)),
            max_running,
            Isolation::Sandbox,
        )
        .await
    }

    /// A backend whose every job is at least this isolated, as when the user turns the VM on for
    /// all jobs.
    pub async fn with_isolation_floor(floor: Isolation) -> Self {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000_000), AtomicU64::new(0)));
        let folder = Arc::new(tempfile::tempdir().unwrap());
        Self::with(
            Arc::default(),
            clock,
            folder,
            Arc::new(AtomicBool::new(false)),
            MAX_RUNNING,
            floor,
        )
        .await
    }

    async fn with(
        store: Arc<MemStore>,
        clock: Arc<ManualClock>,
        folder: Arc<tempfile::TempDir>,
        terminal_open: Arc<AtomicBool>,
        max_running: usize,
        floor: Isolation,
    ) -> Self {
        let (opened, agents) = mpsc::unbounded_channel();
        let last_plan_usage = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(FakeAdapter {
            opened,
            fail_open: Mutex::default(),
            listed: Mutex::default(),
            usage: Mutex::default(),
            usage_calls: AtomicU64::new(0),
            probe_calls: AtomicU64::new(0),
            once_only: AtomicBool::new(false),
            silent_usage: AtomicBool::new(false),
            crash_usage: AtomicBool::new(false),
            slow_usage: Mutex::default(),
            slow_open: Mutex::default(),
            native: AtomicU64::new(1),
            no_native_id: AtomicBool::new(false),
            hold_confirm: Arc::new(AtomicBool::new(false)),
        });
        let gate = Arc::new(GateTerminals { record: terminal_open.clone(), ..Default::default() });
        let engine = Engine::open(Parts {
            store: store.clone(),
            adapters: vec![adapter.clone()],
            planner: Arc::new(FirstPlanner { last_usage: last_plan_usage.clone() }),
            terminals: Some(gate.clone()),
            in_terminal: Some(Arc::new(FakeTerminals { open: terminal_open.clone() })),
            clock: clock.clone(),
            worktrees: folder.path().join("worktrees"),
            max_running,
            git: Some(private_git(folder.path())),
            known: Default::default(),
            isolation_floor: floor,
        })
        .await
        .unwrap();
        Self {
            engine,
            adapter,
            store,
            clock,
            folder,
            terminal_open,
            gate,
            last_plan_usage,
            agents,
            max_running,
            isolation_floor: floor,
        }
    }

    /// The backend dies without a word: the next one finds what is on disk at this moment.
    pub async fn crash(self) -> Self {
        let store = Arc::new(MemStore {
            jobs: Mutex::new(self.store.jobs.lock().unwrap().clone()),
            events: Mutex::new(self.store.events.lock().unwrap().clone()),
            sessions: Mutex::new(self.store.sessions.lock().unwrap().clone()),
            fail_saves: Mutex::default(),
            damaged: Mutex::new(self.store.damaged.lock().unwrap().clone()),
            sweeps: Mutex::default(),
            sweep_mark: Mutex::new(*self.store.sweep_mark.lock().unwrap()),
            queue: Mutex::new(*self.store.queue.lock().unwrap()),
            queue_damaged: Mutex::new(*self.store.queue_damaged.lock().unwrap()),
            notices: Mutex::new(self.store.notices.lock().unwrap().clone()),
            costs: Mutex::new(self.store.costs.lock().unwrap().clone()),
        });
        Self::with(
            store,
            self.clock,
            self.folder,
            self.terminal_open,
            self.max_running,
            self.isolation_floor,
        )
        .await
    }

    /// Ends this backend and starts the next one on the same data.
    pub async fn restart(self) -> Self {
        soon(self.engine.shutdown()).await;
        Self::with(
            self.store,
            self.clock,
            self.folder,
            self.terminal_open,
            self.max_running,
            self.isolation_floor,
        )
        .await
    }

    pub async fn call_as(
        &self,
        peer: Peer,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        match soon(self.engine.call(&peer, method, params)).await? {
            Reply::Value(value) | Reply::Stream(value, _) => Ok(value),
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.call_as(Peer::default(), method, params).await
    }

    pub async fn job(&self, method: &str, params: Value) -> JobInfo {
        serde_json::from_value(self.call(method, params).await.unwrap()).unwrap()
    }

    pub fn spec(&self, prompt: &str) -> Value {
        json!({"prompt": prompt, "cwd": self.folder.path(), "agent": "claude"})
    }

    pub async fn start(&self, prompt: &str) -> JobInfo {
        self.job("job.start", self.spec(prompt)).await
    }

    pub async fn get(&self, job: &str) -> JobInfo {
        self.job("job.get", json!({"job": job})).await
    }

    pub async fn agent(&mut self) -> Agent {
        soon(self.agents.recv()).await.expect("no session was opened")
    }

    /// Whether no session opens within the time given.
    pub async fn no_session_within(&mut self, patience: Duration) -> bool {
        timeout(patience, self.agents.recv()).await.is_err()
    }

    /// For what takes longer than usual.
    pub async fn agent_after(&mut self, patience: Duration) -> Agent {
        timeout(patience, self.agents.recv()).await.expect("no session").expect("no adapter")
    }

    /// A job that was started, with its session, after the task arrived there.
    pub async fn working(&mut self, spec: Value) -> (JobInfo, Agent) {
        let job = self.job("job.start", spec).await;
        let mut agent = self.agent().await;
        agent.told().await;
        self.until(&job.id, JobState::Working).await;
        (job, agent)
    }

    pub async fn events(&self, params: Value) -> mpsc::Receiver<Value> {
        let peer = Peer::default();
        let call = self.engine.call(&peer, "events.subscribe", params);
        match soon(call).await.unwrap() {
            Reply::Stream(_, events) => events,
            Reply::Value(_) => panic!("expected a stream"),
        }
    }

    /// Waits for the event that says the job reached `state`.
    pub async fn until(&self, job: &str, state: JobState) {
        let wanted = serde_json::to_value(state).unwrap();
        let mut events = self.events(json!({"jobs": [job]})).await;
        soon(async {
            loop {
                let event = events.recv().await.expect("the stream ended");
                if event["type"] == "state"
                    && event["state"] == wanted
                    && self.get(job).await.state == state
                {
                    return;
                }
            }
        })
        .await;
    }

    /// Lets time pass, a minute at a time, as a running backend would see it.
    pub async fn pass(&self, minutes: u64) {
        for _ in 0..minutes {
            self.clock.0.fetch_add(MINUTE, Ordering::SeqCst);
            self.clock.1.fetch_add(MINUTE, Ordering::SeqCst);
            soon(self.engine.tick()).await;
        }
    }

    /// Time passes in seconds, less than a minute of working time at a step.
    pub async fn pass_seconds(&self, seconds: u64) {
        self.clock.0.fetch_add(seconds * 1000, Ordering::SeqCst);
        self.clock.1.fetch_add(seconds * 1000, Ordering::SeqCst);
        soon(self.engine.tick()).await;
    }

    /// The computer sleeps.
    pub async fn sleep(&self, minutes: u64) {
        self.clock.0.fetch_add(minutes * MINUTE, Ordering::SeqCst);
        self.clock.1.fetch_add(minutes * MINUTE, Ordering::SeqCst);
        soon(self.engine.tick()).await;
    }

    pub fn last_plan_usage(&self) -> Vec<UsageReport> {
        self.last_plan_usage.lock().unwrap().clone()
    }

    pub fn now(&self) -> Millis {
        self.clock.now()
    }

    /// Sets the clock to any time, earlier or later: a jump the computer's clock can make.
    pub fn set_clock(&self, at: Millis) {
        self.clock.0.store(at, Ordering::SeqCst);
    }

    pub fn report_quota(&self, percent_left: f32, resets_at: Option<Millis>) {
        let window = UsageWindow {
            name: "5 hours".into(),
            percent_left,
            resets_at,
            minutes: None,
            model: None,
        };
        *self.adapter.usage.lock().unwrap() = Some(UsageReport {
            agent: AgentKind::Claude,
            windows: vec![window],
            fetched: self.now(),
            source: "test".into(),
            note: None,
        });
    }

    pub async fn limit_without_reset(&self, agent: &Agent) {
        let end = TurnEnd {
            outcome: Outcome::Limit,
            structured: None,
            error: Some("disk quota exceeded".into()),
            resets_at: None,
        };
        agent.emit(EventBody::TurnEnd(end)).await;
    }

    pub fn stored(&self, job: &str) -> Vec<Value> {
        let events = self.store.events(job, 0, usize::MAX).unwrap();
        events.iter().map(|event| serde_json::to_value(event).unwrap()).collect()
    }

    /// Changes a job's stored state only, as a job that left the store's filter would look.
    pub fn set_stored_state(&self, job: &str, state: JobState) {
        let mut jobs = self.store.jobs.lock().unwrap();
        let record = jobs.iter_mut().find(|record| record.info.id == job).expect("stored");
        record.info.state = state;
    }

    /// Deletes a job's record from the store only, as a sweep does for a job that is gone.
    pub fn remove_stored(&self, job: &str) {
        self.store.jobs.lock().unwrap().retain(|record| record.info.id != job);
    }

    /// Changes a job's record on disk only: a backend that still holds the job does not see it.
    pub fn rename_stored(&self, job: &str, name: &str) {
        let mut jobs = self.store.jobs.lock().unwrap();
        let record = jobs.iter_mut().find(|record| record.info.id == job).expect("stored");
        record.info.title = Some(name.into());
    }

    /// What a power cut can do: the records are on disk, the last events are not.
    pub fn lose_events_after(&self, keep: usize) {
        self.store.events.lock().unwrap().truncate(keep);
    }

    pub fn event_count(&self) -> usize {
        self.store.events.lock().unwrap().len()
    }

    pub async fn settle(&self) {
        let mut busy = self.engine.busy();
        soon(busy.wait_for(|busy| !busy)).await.unwrap();
    }
}

#[allow(dead_code)]
pub fn flag(mut value: watch::Receiver<bool>) -> bool {
    *value.borrow_and_update()
}
