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
use yukioshi_agent_engine::{Clock, Engine, InTerminal, Parts};
use yukioshi_agent_protocol::*;

pub const PATIENCE: Duration = Duration::from_secs(5);
pub const MINUTE: Millis = 60_000;

pub async fn soon<T>(future: impl Future<Output = T>) -> T {
    timeout(PATIENCE, future).await.expect("nothing happened in time")
}

pub struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now(&self) -> Millis {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
pub struct MemStore {
    jobs: Mutex<Vec<JobRecord>>,
    events: Mutex<Vec<Event>>,
    pub fail_saves: Mutex<bool>,
    /// The job whose log cannot be read.
    pub damaged: Mutex<Option<JobId>>,
}

impl Store for MemStore {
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

    fn sweep(&self, _: &Retention, _: Millis) -> Result<Vec<JobId>, StoreError> {
        Ok(Vec::new())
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
            options: Vec::new(),
        }))
        .await;
    }
}

pub struct FakeAdapter {
    opened: mpsc::UnboundedSender<Agent>,
    pub fail_open: Mutex<Vec<AgentError>>,
    /// What `usage` reports; without it the usage is unknown.
    pub usage: Mutex<Option<UsageReport>>,
    /// How many times `usage` was invoked.
    pub usage_calls: AtomicU64,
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
}

struct FakeSession {
    id: String,
    said: mpsc::UnboundedSender<Said>,
    hangs: Arc<AtomicBool>,
    once_only: bool,
    /// Kept so that the channel stays open while the session does.
    _events: mpsc::Sender<AdapterEvent>,
}

#[async_trait]
impl Adapter for FakeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    async fn probe(&self) -> Result<AgentInfo, AgentError> {
        Ok(AgentInfo {
            kind: AgentKind::Claude,
            program: None,
            version: Some("1".into()),
            models: Vec::new(),
            abilities: Abilities::default(),
            problem: None,
        })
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
        let id = spec.resume.clone().unwrap_or_else(|| format!("native-{number}"));
        let (said, heard) = mpsc::unbounded_channel();
        let hangs = Arc::new(AtomicBool::new(false));
        let agent = Agent { spec, hangs: hangs.clone(), events: events.clone(), said: heard };
        self.opened.send(agent).ok();
        let once_only = self.once_only.load(Ordering::SeqCst);
        Ok(Box::new(FakeSession { id, said, hangs, once_only, _events: events }))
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
        Some(self.id.clone())
    }

    async fn send(&self, text: &str, mode: SendMode) -> Result<(), AgentError> {
        self.said.send(Said::Send(text.into(), mode)).ok();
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
    last_plan_usage: Arc<Mutex<Vec<UsageReport>>>,
    agents: mpsc::UnboundedReceiver<Agent>,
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

impl Harness {
    pub async fn new() -> Self {
        let clock = Arc::new(ManualClock(AtomicU64::new(1_000_000)));
        let folder = Arc::new(tempfile::tempdir().unwrap());
        Self::with(Arc::default(), clock, folder, Arc::new(AtomicBool::new(false))).await
    }

    async fn with(
        store: Arc<MemStore>,
        clock: Arc<ManualClock>,
        folder: Arc<tempfile::TempDir>,
        terminal_open: Arc<AtomicBool>,
    ) -> Self {
        let (opened, agents) = mpsc::unbounded_channel();
        let last_plan_usage = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(FakeAdapter {
            opened,
            fail_open: Mutex::default(),
            usage: Mutex::default(),
            usage_calls: AtomicU64::new(0),
            once_only: AtomicBool::new(false),
            silent_usage: AtomicBool::new(false),
            crash_usage: AtomicBool::new(false),
            slow_usage: Mutex::default(),
            slow_open: Mutex::default(),
            native: AtomicU64::new(1),
        });
        let engine = Engine::open(Parts {
            store: store.clone(),
            adapters: vec![adapter.clone()],
            planner: Arc::new(FirstPlanner { last_usage: last_plan_usage.clone() }),
            terminals: None,
            in_terminal: Some(Arc::new(FakeTerminals { open: terminal_open.clone() })),
            clock: clock.clone(),
            worktrees: folder.path().join("worktrees"),
            git: Some(PathBuf::from("git")),
            known: Default::default(),
        })
        .await
        .unwrap();
        Self { engine, adapter, store, clock, folder, terminal_open, last_plan_usage, agents }
    }

    /// The backend dies without a word: the next one finds what is on disk at this moment.
    pub async fn crash(self) -> Self {
        let store = Arc::new(MemStore {
            jobs: Mutex::new(self.store.jobs.lock().unwrap().clone()),
            events: Mutex::new(self.store.events.lock().unwrap().clone()),
            fail_saves: Mutex::default(),
            damaged: Mutex::new(self.store.damaged.lock().unwrap().clone()),
        });
        Self::with(store, self.clock, self.folder, self.terminal_open).await
    }

    /// Ends this backend and starts the next one on the same data.
    pub async fn restart(self) -> Self {
        soon(self.engine.shutdown()).await;
        Self::with(self.store, self.clock, self.folder, self.terminal_open).await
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
            soon(self.engine.tick()).await;
        }
    }

    /// The computer sleeps.
    pub async fn sleep(&self, minutes: u64) {
        self.clock.0.fetch_add(minutes * MINUTE, Ordering::SeqCst);
        soon(self.engine.tick()).await;
    }

    pub fn last_plan_usage(&self) -> Vec<UsageReport> {
        self.last_plan_usage.lock().unwrap().clone()
    }

    pub fn now(&self) -> Millis {
        self.clock.now()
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
