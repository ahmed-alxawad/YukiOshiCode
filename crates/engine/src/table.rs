//! The job table: one task owns all jobs and takes one message at a time, so no two callers can
//! see it half changed. It never waits for an agent or for git, only for the store's queue.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
};

use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use yukioshi_agent_protocol::*;
use yukioshi_agent_router::{
    Admission, DEFAULT_RESERVE, admit, check_every, warning, warning_due, warning_level,
};

use crate::{
    Parts, history::History, journal::Journal, limits, policy, session::*, text::Lines, worktree,
};

pub const MAX_RUNNING: usize = 8;
const MAX_UNFINISHED: usize = 1000;
const MAX_APPROVED: usize = 1000;
/// Tool output and messages beyond this are cut before they are stored.
const MAX_EVENT_TEXT: usize = 1024 * 1024;
const INBOX: usize = 1024;
const CONTINUE: &str = "The previous turn was cut off. Continue the task where you left it, and \
                        check what is already done before you repeat a step.";
const MASK_MARK: &str = "[REDACTED:";
const NOT_SAVED: &str = "the job could not be stored; check the free space on the disk";
const NOT_STORED: &str = "the job's state could not be stored; the backend keeps trying";

type Answered<T> = oneshot::Sender<Result<T, RpcError>>;

pub enum Call {
    Start(Box<(JobSpec, AgentKind)>, Answered<JobInfo>),
    ByClientId(String, oneshot::Sender<Option<JobInfo>>),
    Send(JobId, String, SendMode, Answered<JobInfo>),
    Answer(JobId, String, Answer, Answered<JobInfo>),
    Interrupt(JobId, Answered<JobInfo>),
    Stop(JobId, Answered<JobInfo>),
    Resume(JobId, Answered<JobInfo>),
    /// Lets go of a job's session, so that a terminal can take it.
    HandOver(JobId, Answered<HandOver>),
    Get(Vec<JobId>, Answered<Vec<JobInfo>>),
    List(bool, oneshot::Sender<Vec<JobInfo>>),
    /// The highest event number, and the last one of each job.
    Heads(oneshot::Sender<(u64, Vec<(JobId, u64)>)>),
    Finish(oneshot::Sender<()>),
    Shutdown(oneshot::Sender<Vec<JoinHandle<()>>>),
    Tick(oneshot::Sender<()>),
}

enum Message {
    Call(Call),
    Report {
        job: JobId,
        generation: u64,
        report: Report,
    },
    /// Where the agent works, after the worktree was made.
    Prepared {
        job: JobId,
        generation: u64,
        folder: Result<PathBuf, String>,
    },
    /// What the usage of a held job's agent says about its quota.
    Quota {
        job: JobId,
        generation: u64,
        quota: Quota,
        reason: String,
    },
    /// A read of an agent's usage has finished, so its low levels are checked again.
    Usage(AgentKind),
}

enum Quota {
    UsedUpUntil(Millis),
    Left,
    Unknown,
}

/// Only windows that count for the job's model can stop it.
fn quota(report: &UsageReport, model: Option<&str>, now: Millis) -> Quota {
    let mut windows = report
        .windows
        .iter()
        .filter(|window| window.model.is_none() || window.model.as_deref() == model)
        .peekable();
    if windows.peek().is_none() {
        return Quota::Unknown;
    }
    let used_up: Vec<_> = windows.filter(|window| window.percent_left <= 0.0).collect();
    if used_up.is_empty() {
        return Quota::Left;
    }
    match used_up.iter().filter_map(|window| window.resets_at).max() {
        Some(reset) if reset > now => Quota::UsedUpUntil(reset),
        _ => Quota::Unknown,
    }
}

pub struct HandOver {
    pub info: JobInfo,
    /// Finishes when the backend's own process of the session is gone.
    pub closing: Option<JoinHandle<()>>,
}

/// A handle to the task.
#[derive(Clone)]
pub struct Table {
    inbox: mpsc::Sender<Message>,
    parts: Arc<Parts>,
    journal: Journal,
    pub changed: watch::Receiver<u64>,
    pub busy: watch::Receiver<bool>,
    pub drained: watch::Receiver<bool>,
}

/// A job that holds a session and a turn, which counts against the running limit.
fn is_running(state: JobState) -> bool {
    matches!(state, JobState::Starting | JobState::Working | JobState::Waiting)
}

/// A job the user can still reach: not finished, stopped or failed.
fn is_open(state: JobState) -> bool {
    !matches!(state, JobState::Done | JobState::Failed | JobState::Stopped)
}

fn gone() -> RpcError {
    RpcError::new(RpcError::INTERNAL, "the backend is shutting down")
}

impl Table {
    pub async fn open(parts: Arc<Parts>) -> Result<Self, StoreError> {
        let journal = Journal::start(parts.store.clone())?;
        let store = parts.store.clone();
        let (records, seq) = tokio::task::spawn_blocking(move || store.load())
            .await
            .map_err(|error| StoreError::Io(std::io::Error::other(error)))??;
        let (inbox, queue) = mpsc::channel(INBOX);
        let (changed, changed_rx) = watch::channel(0);
        let (busy, busy_rx) = watch::channel(false);
        let (drained, drained_rx) = watch::channel(false);
        let mut actor = Actor {
            parts: parts.clone(),
            journal: journal.clone(),
            inbox: inbox.downgrade(),
            jobs: HashMap::new(),
            clients: HashMap::new(),
            queue: VecDeque::new(),
            last_read: HashMap::new(),
            warned: HashMap::new(),
            seq,
            draining: false,
            stopping: false,
            last_tick: parts.clock.now(),
            last_sweep: 0,
            changed,
            busy,
            drained,
        };
        actor.restore(records).await?;
        tokio::spawn(actor.run(queue));
        Ok(Self { inbox, parts, journal, changed: changed_rx, busy: busy_rx, drained: drained_rx })
    }

    pub fn now(&self) -> Millis {
        self.parts.clock.now()
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Sends a call to the table and waits for its reply. Dropping this future does not undo it.
    pub async fn ask<T>(
        &self,
        call: impl FnOnce(oneshot::Sender<T>) -> Call,
    ) -> Result<T, RpcError> {
        let (reply, answer) = oneshot::channel();
        self.inbox.send(Message::Call(call(reply))).await.map_err(|_| gone())?;
        answer.await.map_err(|_| gone())
    }

    pub async fn heads(&self) -> Result<(u64, Vec<(JobId, u64)>), RpcError> {
        self.ask(Call::Heads).await
    }
}

struct Live {
    session: Option<SessionTask>,
    /// When the agent last said anything.
    alive: Millis,
    /// Tool calls that have not ended.
    tools: HashSet<String>,
    idle_since: Option<Millis>,
    /// Tokens used before this session, which reports its own totals.
    base: Tokens,
    interrupting: bool,
    /// Bytes at the front of the stored text that the agent has confirmed.
    delivered: usize,
    /// Lengths of the texts that are on their way, oldest first.
    on_the_way: VecDeque<usize>,
    lines: Lines,
}

struct Job {
    record: JobRecord,
    /// The project of the job, made once its working folder is ready. The rules judge paths by it.
    project: Option<ProjectRoot>,
    /// Goes up with each new session, so that late reports of an older one are ignored.
    generation: u64,
    live: Option<Live>,
    closing: Option<JoinHandle<()>>,
    /// Working time not yet taken off the minutes that are left, which the record holds.
    worked: Millis,
    restarts: VecDeque<Millis>,
    /// Restarts since the agent last got anything done.
    fruitless: u32,
    /// Limits in a row for which no reset time could be found.
    blind: u32,
    /// What the user approved for the rest of the job. Not kept over a restart: then it asks again.
    approved: Vec<(Action, String)>,
    /// The last save of the record failed, so the store has an older state. Retried every tick.
    unsaved: bool,
    /// The user asked to stop the job, and the store has not taken the stop yet.
    stop_wanted: bool,
}

impl Job {
    fn new(record: JobRecord) -> Self {
        Self {
            record,
            project: None,
            generation: 0,
            live: None,
            closing: None,
            worked: 0,
            restarts: VecDeque::new(),
            fruitless: 0,
            blind: 0,
            approved: Vec::new(),
            unsaved: false,
            stop_wanted: false,
        }
    }

    fn state(&self) -> JobState {
        self.record.info.state
    }

    fn has_session(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.session.is_some())
    }

    fn command(&self, command: Command) -> Result<(), RpcError> {
        let session = self.live.as_ref().and_then(|live| live.session.as_ref());
        if session.is_some_and(|session| session.command(command)) {
            return Ok(());
        }
        Err(RpcError::new(RpcError::WRONG_STATE, "the agent is not taking messages; try again"))
    }

    /// Adds text that the next session has to deliver.
    fn hold_text(&mut self, text: &str) {
        let prompt = &mut self.record.spec.prompt;
        if !prompt.is_empty() {
            prompt.push_str("\n\n");
        }
        prompt.push_str(text);
    }
}

struct Actor {
    parts: Arc<Parts>,
    journal: Journal,
    inbox: mpsc::WeakSender<Message>,
    jobs: HashMap<JobId, Job>,
    clients: HashMap<String, JobId>,
    queue: VecDeque<JobId>,
    /// When each agent's quota was last read again, and the low level last told to the user.
    last_read: HashMap<AgentKind, Millis>,
    warned: HashMap<AgentKind, f32>,
    seq: u64,
    draining: bool,
    stopping: bool,
    last_tick: Millis,
    last_sweep: Millis,
    changed: watch::Sender<u64>,
    busy: watch::Sender<bool>,
    drained: watch::Sender<bool>,
}

fn not_found(job: &str) -> RpcError {
    RpcError::new(RpcError::NOT_FOUND, format!("there is no job {job}"))
}

fn wrong_state(message: impl Into<String>) -> RpcError {
    RpcError::new(RpcError::WRONG_STATE, message)
}

fn cut(text: &mut String) {
    if text.len() <= MAX_EVENT_TEXT {
        return;
    }
    let mut end = MAX_EVENT_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str("\n[cut: too long to keep]");
}

/// What a new turn is told: the texts that wait, or else to go on.
fn to_send(waiting: &str) -> String {
    let text = waiting.trim_start_matches('\n');
    if text.is_empty() { CONTINUE.to_owned() } else { text.to_owned() }
}

fn add(base: Tokens, session: Tokens) -> Tokens {
    Tokens {
        input: base.input + session.input,
        output: base.output + session.output,
        cache_read: base.cache_read + session.cache_read,
        cache_write: base.cache_write + session.cache_write,
        cost_usd: match (base.cost_usd, session.cost_usd) {
            (None, None) => None,
            (before, now) => Some(before.unwrap_or(0.0) + now.unwrap_or(0.0)),
        },
    }
}

impl Actor {
    fn now(&self) -> Millis {
        self.parts.clock.now()
    }

    /// Takes over the jobs of the last run. Unfinished ones are resumed.
    async fn restore(&mut self, mut records: Vec<JobRecord>) -> Result<(), StoreError> {
        records.sort_by_key(|record| (record.info.created, record.info.id.clone()));
        let saved = records.iter().map(|record| record.info.last_seq).max();
        self.seq = self.seq.max(saved.unwrap_or(0));
        for record in records {
            let id = record.info.id.clone();
            if let Some(client) = &record.info.client_id {
                self.clients.insert(client.clone(), id.clone());
            }
            let mut job = Job::new(record);
            let state = job.state();
            if !state.is_final() {
                // The record's number stands in for a log that cannot be read.
                match History::read(&self.journal, &id).await {
                    Ok(history) => {
                        job.record.info.last_seq = job.record.info.last_seq.max(history.last_seq);
                    }
                    Err(error) => tracing::warn!(job = %id, %error, "cannot read the event log"),
                }
            }
            // Records from before the store set the flag can only be told by their marker.
            let masked = job
                .record
                .prompt_masked
                .unwrap_or_else(|| job.record.spec.prompt.contains(MASK_MARK));
            if masked {
                job.record.spec.prompt.clear();
                job.record.prompt_masked = Some(false);
            }
            let info = &job.record.info;
            // A session that was only named to be continued has not seen the task yet.
            let untold = info.turns == 0 && info.native_session_id == job.record.spec.resume;
            let lost = masked && (info.native_session_id.is_none() || untold);
            self.jobs.insert(id.clone(), job);
            if masked && !state.is_final() {
                if lost {
                    let reason = "the task held a secret, which is not stored; start the job again";
                    self.finish(&id, JobState::Failed, Some(reason.into())).await;
                    continue;
                }
                let text = "a message held a secret, which is not stored; send it again";
                self.notice(&id, Level::Warning, text).await;
                self.save(&id).await;
            }
            match state {
                JobState::Idle => self.set_state(&id, JobState::Done).await,
                JobState::Queued => self.queue.push_back(id),
                JobState::Starting | JobState::Working | JobState::Waiting => {
                    self.restore_running(&id).await;
                }
                JobState::Held | JobState::Done | JobState::Failed | JobState::Stopped => {}
            }
        }
        self.schedule().await;
        self.publish_flags();
        Ok(())
    }

    async fn restore_running(&mut self, id: &str) {
        // The agent asks again when it goes on.
        self.close_requests(id).await;
        if self.open_in_terminal(id).await {
            // Resuming it here would be a second program on the same session.
            let text = "its agent is still open in a terminal; send a message after it ends";
            self.notice(id, Level::Info, text).await;
            self.set_state(id, JobState::Idle).await;
            return;
        }
        self.enqueue(id).await;
    }

    /// Whether a terminal still has the job's session open. When that cannot be told, the job is
    /// resumed as before, and the reason is logged.
    async fn open_in_terminal(&self, id: &str) -> bool {
        let Some(terminals) = &self.parts.in_terminal else { return false };
        let Some(session) =
            self.jobs.get(id).and_then(|job| job.record.info.native_session_id.clone())
        else {
            return false;
        };
        match terminals.holds(&session).await {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(job = %id, %error, "cannot tell whether a terminal has the session");
                false
            }
        }
    }

    async fn run(mut self, mut queue: mpsc::Receiver<Message>) {
        while let Some(message) = queue.recv().await {
            match message {
                Message::Call(call) => self.call(call).await,
                Message::Report { job, generation, report } => {
                    if self.is_current(&job, generation) {
                        self.report(&job, report).await;
                    }
                }
                Message::Prepared { job, generation, folder } => {
                    if self.is_current(&job, generation) {
                        self.prepared(&job, folder).await;
                    }
                }
                Message::Usage(agent) => self.warn_for(agent).await,
                Message::Quota { job, generation, quota, reason } => {
                    if self.is_current(&job, generation) {
                        self.quota_known(&job, quota, reason).await;
                    }
                }
            }
            if !self.stopping {
                self.schedule().await;
            }
            self.publish_flags();
        }
    }

    fn is_current(&self, job: &str, generation: u64) -> bool {
        !self.stopping && self.jobs.get(job).is_some_and(|job| job.generation == generation)
    }

    fn publish_flags(&mut self) {
        let busy = self.jobs.values().any(|job| job.state().keeps_backend_alive());
        self.busy.send_if_modified(|old| std::mem::replace(old, busy) != busy);
        let running = self
            .jobs
            .values()
            .any(|job| matches!(job.state(), JobState::Starting | JobState::Working));
        let drained = self.draining && !running;
        self.drained.send_if_modified(|old| std::mem::replace(old, drained) != drained);
    }

    async fn call(&mut self, call: Call) {
        // A caller that went away does not undo what it asked for.
        match call {
            Call::Start(start, reply) => {
                let (spec, agent) = *start;
                drop(reply.send(self.start(spec, agent).await));
            }
            Call::ByClientId(client, reply) => {
                let info = self.clients.get(&client).and_then(|id| self.info(id).ok());
                drop(reply.send(info));
            }
            Call::Send(job, text, mode, reply) => {
                let done = self.send(&job, text, mode).await;
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::Answer(job, request, answer, reply) => {
                let done = self.answer(&job, &request, answer).await;
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::Interrupt(job, reply) => {
                let done = self.interrupt(&job).await;
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::Stop(job, reply) => {
                let done = self.stop(&job).await;
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::Resume(job, reply) => {
                let done = self.resume(&job).await;
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::HandOver(job, reply) => drop(reply.send(self.hand_over(&job).await)),
            Call::Get(jobs, reply) => {
                drop(reply.send(jobs.iter().map(|job| self.info(job)).collect()));
            }
            Call::List(all, reply) => {
                let mut jobs: Vec<JobInfo> = self
                    .jobs
                    .values()
                    .filter(|job| all || !job.state().is_final())
                    .map(|job| job.record.info.clone())
                    .collect();
                jobs.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
                drop(reply.send(jobs));
            }
            Call::Heads(reply) => {
                let jobs = self
                    .jobs
                    .iter()
                    .map(|(id, job)| (id.clone(), job.record.info.last_seq))
                    .collect();
                drop(reply.send((self.seq, jobs)));
            }
            Call::Finish(reply) => {
                self.draining = true;
                let _ = reply.send(());
            }
            Call::Shutdown(reply) => drop(reply.send(self.shutdown().await)),
            Call::Tick(reply) => {
                self.tick().await;
                let _ = reply.send(());
            }
        }
    }

    /// Stops a job. The stop is stored before the session is closed. If the store refuses it, the
    /// job keeps running and the stop is retried on every tick, so that a crash cannot start a job
    /// that the user stopped.
    async fn stop(&mut self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        if job.state().is_final() {
            job.stop_wanted = false;
            return Ok(());
        }
        job.stop_wanted = true;
        let mut record = job.record.clone();
        record.info.state = JobState::Stopped;
        record.info.error = None;
        if let Err(error) = self.journal.save(&record).await {
            tracing::error!(job = %id, %error, "cannot store the stop");
            let message = format!(
                "the job is still running: the stop could not be stored ({error}); \
                 it is retried while the backend runs"
            );
            return Err(RpcError::new(RpcError::INTERNAL, message));
        }
        if let Some(job) = self.jobs.get_mut(id) {
            job.stop_wanted = false;
        }
        self.finish(id, JobState::Stopped, None).await;
        Ok(())
    }

    async fn retry_stores(&mut self) {
        let wanted: Vec<JobId> =
            self.jobs.iter().filter(|(_, job)| job.stop_wanted).map(|(id, _)| id.clone()).collect();
        for id in wanted {
            // The refusal was logged when it happened; the stop stays wanted until it is stored.
            let _ = self.stop(&id).await;
        }
        let unsaved: Vec<JobId> =
            self.jobs.iter().filter(|(_, job)| job.unsaved).map(|(id, _)| id.clone()).collect();
        for id in unsaved {
            self.save(&id).await;
        }
    }

    fn info(&self, job: &str) -> Result<JobInfo, RpcError> {
        self.jobs.get(job).map(|job| job.record.info.clone()).ok_or_else(|| not_found(job))
    }

    // --- Records and events ---

    async fn emit_from(&mut self, id: &str, parent_tool: Option<String>, body: EventBody) {
        let now = self.now();
        let Some(job) = self.jobs.get_mut(id) else { return };
        self.seq += 1;
        job.record.info.last_seq = self.seq;
        job.record.info.updated = now;
        let event = Event { seq: self.seq, job: id.to_owned(), time: now, parent_tool, body };
        self.journal.append(event).await;
    }

    async fn emit(&mut self, id: &str, body: EventBody) {
        self.emit_from(id, None, body).await;
    }

    async fn notice(&mut self, id: &str, level: Level, text: impl Into<String>) {
        self.emit(id, EventBody::Notice { level, text: text.into() }).await;
    }

    /// The record decides what happens after a crash, so it is on disk before this returns. When
    /// the store refuses it, the user is told once and the save is retried on every tick.
    async fn save(&mut self, id: &str) -> bool {
        let Some(job) = self.jobs.get(id) else { return false };
        let saved = self.journal.save(&job.record).await;
        let Some(job) = self.jobs.get_mut(id) else { return false };
        match saved {
            Ok(()) => {
                job.unsaved = false;
                true
            }
            Err(error) => {
                tracing::error!(job = %id, %error, "cannot save the job");
                if !job.unsaved {
                    job.unsaved = true;
                    self.notice(id, Level::Warning, NOT_STORED).await;
                }
                false
            }
        }
    }

    async fn set_state(&mut self, id: &str, state: JobState) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        if job.state() == state {
            return;
        }
        job.record.info.state = state;
        if state != JobState::Held && job.record.info.held_until.take().is_some() {
            // The reason for waiting says nothing about what follows.
            if !state.is_final() {
                job.record.info.error = None;
            }
        }
        // Saved with the number of the event below, which follows the record.
        job.record.info.last_seq = self.seq + 1;
        self.save(id).await;
        self.emit(id, EventBody::State { state }).await;
        self.attention(id, state).await;
        self.changed.send_modify(|version| *version += 1);
    }

    /// A notice for the states that someone may be waiting for. Stopped is left out: the user
    /// stopped it. The text names only the job, never its prompt or an answer.
    async fn attention(&mut self, id: &str, state: JobState) {
        let (level, text) = match state {
            JobState::Waiting => (Level::Warning, "waits for your answer"),
            JobState::Done => (Level::Info, "has finished"),
            JobState::Failed => (Level::Error, "has failed"),
            _ => return,
        };
        self.notice(id, level, format!("job {id} {text}")).await;
    }

    async fn close_requests(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        for request in std::mem::take(&mut job.record.info.requests) {
            self.emit(id, EventBody::RequestClosed { id: request.id, answer: None }).await;
        }
    }

    async fn flush_text(&mut self, id: &str) {
        let live = self.jobs.get_mut(id).and_then(|job| job.live.as_mut());
        if let Some((parent, body)) = live.and_then(|live| live.lines.flush()) {
            self.emit_from(id, parent, body).await;
        }
    }

    // --- Sessions ---

    /// Lets go of the session. Its late reports are ignored.
    async fn drop_session(&mut self, id: &str) {
        self.flush_text(id).await;
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.generation += 1;
        if let Some(session) = job.live.take().and_then(|live| live.session) {
            job.closing = Some(session.close());
        }
    }

    async fn finish(&mut self, id: &str, state: JobState, error: Option<String>) {
        self.close_requests(id).await;
        self.drop_session(id).await;
        self.queue.retain(|queued| queued != id);
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.record.info.error = error;
        let closing = job.closing.take();
        let info = &job.record.info;
        let worktree = info.worktree.clone().map(|tree| (info.cwd.clone(), tree));
        self.set_state(id, state).await;
        if matches!(state, JobState::Failed | JobState::Stopped) {
            self.note_parent(id, state).await;
        }
        let git = self.parts.git.clone();
        let cleanup = tokio::spawn(async move {
            if let Some(closing) = closing {
                let _ = closing.await;
            }
            if let (Some(git), Some((cwd, tree))) = (git, worktree)
                && let Err(error) = worktree::remove_if_unchanged(&git, &cwd, &tree).await
            {
                tracing::warn!(worktree = %tree.display(), %error, "the worktree is kept");
            }
        });
        // A resumed job waits for this before it touches the session or the worktree.
        if let Some(job) = self.jobs.get_mut(id) {
            job.closing = Some(cleanup);
        }
    }

    fn running(&self) -> usize {
        self.jobs.values().filter(|job| is_running(job.state())).count()
    }

    async fn enqueue(&mut self, id: &str) {
        self.set_state(id, JobState::Queued).await;
        if !self.queue.iter().any(|queued| queued == id) {
            self.queue.push_back(id.to_owned());
        }
    }

    async fn schedule(&mut self) {
        // Each waiting job is looked at once per round, so that one that must wait does not hold
        // back the others.
        for _ in 0..self.queue.len() {
            if self.draining || self.running() >= MAX_RUNNING {
                return;
            }
            let Some(id) = self.queue.pop_front() else { return };
            if self.jobs.get(&id).is_some_and(|job| job.state() == JobState::Queued) {
                self.admit_queued(&id).await;
            }
        }
    }

    /// Starts a queued job when its agent has quota for it. Otherwise the job waits in the queue,
    /// or is held until the quota resets, and the reason is kept on the job.
    async fn admit_queued(&mut self, id: &str) {
        let now = self.now();
        let Some(job) = self.jobs.get(id) else { return };
        let agent = job.record.info.agent;
        let left = self.parts.left_of(agent, job.record.info.model.as_deref(), now);
        if left.is_none() && !self.last_read.contains_key(&agent) {
            // The quota is read first, so that the job is judged by real numbers.
            self.last_read.insert(agent, now);
            self.read_usage(agent);
            self.queue.push_back(id.to_owned());
            return;
        }
        let running = self.running_of(agent);
        match admit(left.map(|(left, _)| left), DEFAULT_RESERVE, running) {
            Admission::Start => {
                if let Some(job) = self.jobs.get_mut(id) {
                    job.record.info.error = None;
                }
                self.run_job(id).await;
            }
            Admission::Queue(reason) => {
                self.queue.push_back(id.to_owned());
                self.wait_note(id, reason).await;
            }
            Admission::Hold(reason) => {
                let reset = left.and_then(|(_, reset)| reset).filter(|at| *at > now);
                let until = reset.unwrap_or(now + limits::BLIND_WAIT);
                self.hold(id, Some(until), reason).await;
            }
        }
    }

    /// Keeps the reason a job waits for, and tells the user only when the reason changes.
    async fn wait_note(&mut self, id: &str, reason: String) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        if job.record.info.error.as_deref() == Some(reason.as_str()) {
            return;
        }
        job.record.info.error = Some(reason.clone());
        self.save(id).await;
        self.notice(id, Level::Warning, format!("waiting: {reason}")).await;
    }

    fn running_of(&self, agent: AgentKind) -> usize {
        self.jobs
            .values()
            .filter(|job| job.record.info.agent == agent && is_running(job.state()))
            .count()
    }

    /// Reads the quota of each agent with open jobs again, more often when many jobs run or little
    /// is left, and tells the user once for each low level.
    async fn watch_quota(&mut self, now: Millis) {
        let agents: BTreeSet<AgentKind> = self
            .jobs
            .values()
            .filter(|job| is_open(job.state()))
            .map(|job| job.record.info.agent)
            .collect();
        for agent in agents {
            let left = self.parts.left_of(agent, None, now);
            let every = check_every(left.map(|(left, _)| left), self.running_of(agent));
            let due =
                self.last_read.get(&agent).is_none_or(|last| now.saturating_sub(*last) >= every);
            if due {
                self.last_read.insert(agent, now);
                self.read_usage(agent);
            }
            self.warn_low(agent, left, now).await;
        }
    }

    /// Reads the usage in the background. A failed read leaves the old report in place, and the
    /// reason goes to the log.
    fn read_usage(&self, agent: AgentKind) {
        let Some(adapter) = self.parts.adapter(agent) else { return };
        let (inbox, parts) = (self.inbox.clone(), self.parts.clone());
        tokio::spawn(async move {
            match tokio::time::timeout(limits::PROBE_TIMEOUT, adapter.usage()).await {
                Ok(Ok(report)) => parts.remember_usage(report),
                Ok(Err(error)) => tracing::warn!(%error, ?agent, "cannot read the quota"),
                Err(_) => tracing::warn!(?agent, "reading the quota timed out"),
            }
            if let Some(inbox) = inbox.upgrade() {
                let _ = inbox.send(Message::Usage(agent)).await;
            }
        });
    }

    /// Checks the low levels of an agent with the newest report it has sent.
    async fn warn_for(&mut self, agent: AgentKind) {
        let now = self.now();
        let left = self.parts.left_of(agent, None, now);
        self.warn_low(agent, left, now).await;
    }

    /// Tells the user, once, that an agent's quota fell to a low level. The notice goes to one
    /// open job of that agent and carries the reset time.
    async fn warn_low(
        &mut self,
        agent: AgentKind,
        left: Option<(f32, Option<Millis>)>,
        now: Millis,
    ) {
        let Some((left, resets_at)) = left else { return };
        let Some(level) = warning_due(self.warned.get(&agent).copied(), left) else {
            if warning_level(left).is_none() {
                self.warned.remove(&agent);
            }
            return;
        };
        let target = self
            .jobs
            .values()
            .find(|job| job.record.info.agent == agent && is_open(job.state()))
            .map(|job| job.record.info.id.clone());
        let Some(id) = target else { return };
        self.warned.insert(agent, level);
        self.notice(&id, Level::Warning, warning(agent, level, left, resets_at, now)).await;
    }

    /// Gives a queued job its turn: in the session that is open, or in a new one.
    async fn run_job(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        if job.has_session() {
            let text = to_send(&job.record.spec.prompt);
            let length = job.record.spec.prompt.len();
            if job.command(Command::Send(text, SendMode::Queue)).is_ok() {
                if let Some(live) = job.live.as_mut() {
                    live.on_the_way.push_back(length);
                }
                self.working(id).await;
                return;
            }
            self.drop_session(id).await;
        }
        self.open_session(id).await;
    }

    async fn working(&mut self, id: &str) {
        let now = self.now();
        if let Some(live) = self.jobs.get_mut(id).and_then(|job| job.live.as_mut()) {
            live.alive = now;
            live.idle_since = None;
        }
        self.set_state(id, JobState::Working).await;
    }

    async fn open_session(&mut self, id: &str) {
        let now = self.now();
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.generation += 1;
        let generation = job.generation;
        job.live = Some(Live {
            session: None,
            alive: now,
            tools: HashSet::new(),
            idle_since: None,
            base: job.record.info.tokens,
            interrupting: false,
            delivered: 0,
            on_the_way: VecDeque::new(),
            lines: Lines::default(),
        });
        let spec = &job.record.spec;
        let worktree = spec.worktree.then(|| self.parts.worktrees.join(id));
        let cwd = spec.cwd.clone();
        job.record.info.worktree.clone_from(&worktree);
        self.set_state(id, JobState::Starting).await;

        let git = self.parts.git.clone();
        let previous = self.jobs.get_mut(id).and_then(|job| job.closing.take());
        let inbox = self.inbox.clone();
        let job_id = id.to_owned();
        let preparing = tokio::spawn(async move {
            // Two processes must not work on one agent session. Every step of the old one has
            // its own time limit.
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let folder = match (worktree, git) {
                (None, _) => Ok(cwd),
                (Some(tree), Some(git)) => worktree::prepare(&git, &cwd, &tree).await,
                (Some(_), None) => Err("git is not installed, so there is no worktree".into()),
            };
            if let Some(inbox) = inbox.upgrade() {
                let _ = inbox.send(Message::Prepared { job: job_id, generation, folder }).await;
            }
        });
        if let Some(job) = self.jobs.get_mut(id) {
            job.closing = Some(preparing);
        }
    }

    async fn prepared(&mut self, id: &str, folder: Result<PathBuf, String>) {
        let folder = match folder {
            Ok(folder) => folder,
            Err(reason) => return self.finish(id, JobState::Failed, Some(reason)).await,
        };
        let project = project_root(&folder);
        let adapter = self.jobs.get(id).and_then(|job| self.parts.adapter(job.record.info.agent));
        let Some(adapter) = adapter else {
            let reason = "this backend has no adapter for the agent".to_owned();
            return self.finish(id, JobState::Failed, Some(reason)).await;
        };
        let inbox = self.inbox.clone();
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.project = Some(project);
        let record = &job.record;
        let text = &record.spec.prompt;
        let opening = Opening {
            adapter,
            spec: SessionSpec {
                cwd: folder,
                model: record.info.model.clone(),
                effort: record.spec.effort.clone(),
                policy: record.spec.policy.clone(),
                output_schema: record.spec.output_schema.clone(),
                resume: record.info.native_session_id.clone(),
                instructions: None,
            },
            first_text: to_send(text),
        };
        let generation = job.generation;
        let id = id.to_owned();
        let report = move |report| -> ReportFuture {
            let inbox = inbox.clone();
            let job = id.clone();
            Box::pin(async move {
                if let Some(inbox) = inbox.upgrade() {
                    let _ = inbox.send(Message::Report { job, generation, report }).await;
                }
            })
        };
        job.closing = None;
        if let Some(live) = job.live.as_mut() {
            live.on_the_way.push_back(job.record.spec.prompt.len());
            live.session = Some(SessionTask::start(opening, report));
        }
    }

    // --- Reports of a session ---

    async fn report(&mut self, id: &str, report: Report) {
        match report {
            Report::Event(event) => self.event(id, event).await,
            Report::Opened { native_session_id, stored } => {
                if self.note_session(id, native_session_id).await {
                    let _ = stored.send(());
                }
            }
            Report::Delivered => self.delivered(id).await,
            Report::Failed(error) => self.failed(id, error).await,
            Report::Gone => self.gone(id, "the agent ended".into()).await,
        }
    }

    /// False when the id could not be stored, which ends the job.
    async fn note_session(&mut self, id: &str, native: Option<String>) -> bool {
        let Some(job) = self.jobs.get_mut(id) else { return false };
        if native.is_none() || job.record.info.native_session_id == native {
            return true;
        }
        job.record.info.native_session_id = native;
        self.forget_delivered(id);
        let saved = self.save(id).await;
        if !saved {
            self.finish(id, JobState::Failed, Some(NOT_SAVED.into())).await;
        }
        saved
    }

    /// Once the agent has a text and can be resumed, the text is not sent again.
    fn forget_delivered(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let Some(live) = job.live.as_mut() else { return };
        let prompt = &mut job.record.spec.prompt;
        if job.record.info.native_session_id.is_some() && prompt.is_char_boundary(live.delivered) {
            prompt.drain(..live.delivered);
            live.delivered = 0;
        }
    }

    async fn delivered(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        if let Some(live) = job.live.as_mut() {
            live.delivered += live.on_the_way.pop_front().unwrap_or(0);
        }
        self.forget_delivered(id);
        if self.jobs.get(id).is_some_and(|job| job.state() == JobState::Starting) {
            self.working(id).await;
        }
        self.save(id).await;
    }

    /// Gives a text to the open session. It stays stored until the agent has confirmed it.
    async fn deliver(&mut self, id: &str, text: &str, mode: SendMode) -> Result<(), RpcError> {
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        let before = job.record.spec.prompt.len();
        job.hold_text(text);
        let length = job.record.spec.prompt.len() - before;
        self.save(id).await;
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        let sent = job.command(Command::Send(text.to_owned(), mode));
        match &sent {
            Ok(()) => {
                if let Some(live) = job.live.as_mut() {
                    live.on_the_way.push_back(length);
                }
            }
            // The caller is told and may send it again, so it must not go out twice.
            Err(_) => {
                job.record.spec.prompt.truncate(before);
                self.save(id).await;
            }
        }
        sent
    }

    async fn failed(&mut self, id: &str, error: AgentError) {
        match error {
            AgentError::Limit { resets_at } => {
                self.hold(id, resets_at, error.to_string()).await;
            }
            AgentError::NotInstalled(_) | AgentError::SignedOut(_) | AgentError::Unsupported(_) => {
                self.finish(id, JobState::Failed, Some(error.to_string())).await;
            }
            _ => self.gone(id, error.to_string()).await,
        }
    }

    /// The session is lost. A job that was in a turn is restarted.
    async fn gone(&mut self, id: &str, reason: String) {
        let Some(job) = self.jobs.get(id) else { return };
        match job.state() {
            JobState::Starting | JobState::Working | JobState::Waiting => {
                if job.live.as_ref().is_some_and(|live| live.interrupting) {
                    self.turn_over(id).await;
                    self.drop_session(id).await;
                } else {
                    self.restart(id, &reason).await;
                }
            }
            _ => self.drop_session(id).await,
        }
    }

    /// Resumes a job in a new session, unless that has been tried too often.
    async fn restart(&mut self, id: &str, reason: &str) {
        let now = self.now();
        self.close_requests(id).await;
        self.drop_session(id).await;
        let Some(job) = self.jobs.get_mut(id) else { return };
        if !limits::may_restart(&mut job.restarts, job.fruitless, now) {
            let error = format!(
                "stopped after {} restarts without getting on; the last reason: {reason}",
                limits::MAX_RESTARTS
            );
            return self.finish(id, JobState::Failed, Some(error)).await;
        }
        job.restarts.push_back(now);
        job.fruitless += 1;
        job.record.info.restarts += 1;
        self.notice(id, Level::Warning, format!("restarting the agent: {reason}")).await;
        self.enqueue(id).await;
    }

    /// Waits for the quota. A held job always has a time at which it goes on.
    async fn hold(&mut self, id: &str, resets_at: Option<Millis>, reason: String) {
        let now = self.now();
        self.close_requests(id).await;
        self.drop_session(id).await;
        let Some(job) = self.jobs.get_mut(id) else { return };
        let reset = resets_at.filter(|at| *at > now);
        job.record.info.held_until = Some(reset.unwrap_or(now + limits::BLIND_WAIT));
        job.record.info.error = Some(reason.clone());
        let (agent, model) = (job.record.info.agent, job.record.info.model.clone());
        let generation = job.generation;
        self.queue.retain(|queued| queued != id);
        self.set_state(id, JobState::Held).await;
        self.notice(id, Level::Warning, format!("waiting for the quota: {reason}")).await;
        if reset.is_none() {
            self.look_up_quota(id, generation, agent, model, reason);
        }
    }

    fn look_up_quota(
        &self,
        id: &str,
        generation: u64,
        agent: AgentKind,
        model: Option<String>,
        reason: String,
    ) {
        let Some(adapter) = self.parts.adapter(agent) else { return };
        let (inbox, parts, job) = (self.inbox.clone(), self.parts.clone(), id.to_owned());
        tokio::spawn(async move {
            let read = tokio::time::timeout(limits::PROBE_TIMEOUT, adapter.usage()).await;
            let quota = match read {
                Ok(Ok(report)) => {
                    let quota = quota(&report, model.as_deref(), parts.clock.now());
                    parts.remember_usage(report);
                    quota
                }
                _ => Quota::Unknown,
            };
            if let Some(inbox) = inbox.upgrade() {
                let _ = inbox.send(Message::Quota { job, generation, quota, reason }).await;
            }
        });
    }

    async fn quota_known(&mut self, id: &str, quota: Quota, reason: String) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        if job.state() != JobState::Held {
            return;
        }
        match quota {
            Quota::UsedUpUntil(reset) => {
                job.blind = 0;
                job.record.info.held_until = Some(reset);
                self.save(id).await;
            }
            // It was something else that only sounded like a limit.
            Quota::Left => self.finish(id, JobState::Failed, Some(reason)).await,
            Quota::Unknown if job.blind >= limits::BLIND_TRIES => {
                self.finish(id, JobState::Failed, Some(reason)).await;
            }
            Quota::Unknown => job.blind += 1,
        }
    }

    async fn event(&mut self, id: &str, event: AdapterEvent) {
        let now = self.now();
        let Some(job) = self.jobs.get_mut(id) else { return };
        let Some(live) = job.live.as_mut() else { return };
        live.alive = now;
        let AdapterEvent { parent_tool, mut body } = event;
        if let EventBody::Text { delta } | EventBody::Thinking { delta } = &body {
            let thinking = matches!(body, EventBody::Thinking { .. });
            let ready = live.lines.push(parent_tool, thinking, delta);
            job.fruitless = 0;
            self.active_again(id).await;
            for (parent, piece) in ready {
                self.emit_from(id, parent, piece).await;
            }
            return;
        }
        // Other events pass by: cutting a line here could split a secret in two.
        if matches!(
            body,
            EventBody::Message { .. }
                | EventBody::Tool(_)
                | EventBody::FileChange(_)
                | EventBody::Request(_)
                | EventBody::Notice { .. }
                | EventBody::TurnEnd(_)
                | EventBody::Exit { .. }
        ) {
            self.flush_text(id).await;
        }
        match &mut body {
            // The state is decided here, not by the adapter.
            EventBody::State { .. } => return,
            EventBody::Message { text } => cut(text),
            EventBody::Tool(tool) => {
                if let Some(output) = &mut tool.output {
                    cut(output);
                }
            }
            _ => {}
        }
        match &body {
            EventBody::Request(request) => {
                let request = request.clone();
                return self.request(id, parent_tool, request).await;
            }
            EventBody::RequestClosed { id: request, .. } => {
                let request = request.clone();
                self.emit_from(id, parent_tool, body).await;
                return self.request_gone(id, &request).await;
            }
            EventBody::Tokens(tokens) if parent_tool.is_none() => {
                if let Some(job) = self.jobs.get_mut(id)
                    && let Some(live) = job.live.as_ref()
                {
                    job.record.info.tokens = add(live.base, *tokens);
                }
            }
            EventBody::Usage(report) => self.parts.remember_usage(report.clone()),
            EventBody::Tool(tool) => self.tool(id, &tool.id, tool.status),
            EventBody::Started { native_session_id, model } => {
                let (native, model) = (native_session_id.clone(), model.clone());
                if let Some(job) = self.jobs.get_mut(id)
                    && model.is_some()
                {
                    job.record.info.model = model;
                }
                self.note_session(id, native).await;
            }
            _ => {}
        }
        if matches!(body, EventBody::Message { .. } | EventBody::FileChange(_))
            && let Some(job) = self.jobs.get_mut(id)
        {
            job.fruitless = 0;
        }
        if matches!(body, EventBody::Message { .. } | EventBody::Tool(_) | EventBody::FileChange(_))
        {
            self.active_again(id).await;
        }
        let end = match &body {
            EventBody::TurnEnd(end) => Some(end.clone()),
            _ => None,
        };
        let exit = match &body {
            EventBody::Exit { code, reason } => Some(
                reason.clone().unwrap_or_else(|| format!("the agent ended with code {code:?}")),
            ),
            _ => None,
        };
        let cost = matches!(body, EventBody::Tokens(_));
        self.emit_from(id, parent_tool.clone(), body).await;
        if let Some(end) = end.filter(|_| parent_tool.is_none()) {
            self.turn_end(id, end).await;
        } else if let Some(reason) = exit {
            self.gone(id, reason).await;
        } else if cost {
            self.enforce_limits(id).await;
        }
    }

    /// An idle session that speaks again has started a queued turn.
    async fn active_again(&mut self, id: &str) {
        let state = self.jobs.get(id).map(Job::state);
        if matches!(state, Some(JobState::Starting | JobState::Idle)) {
            self.working(id).await;
        }
    }

    fn tool(&mut self, id: &str, tool: &str, status: ToolStatus) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let Some(live) = job.live.as_mut() else { return };
        if status == ToolStatus::Running {
            live.tools.insert(tool.to_owned());
        } else {
            live.tools.remove(tool);
            job.fruitless = 0;
        }
    }

    async fn turn_end(&mut self, id: &str, end: TurnEnd) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        // A turn the quota cut short is not finished. It is not counted, so the job goes on with
        // it after the reset and the turn limit still ends it.
        if end.outcome != Outcome::Limit {
            job.record.info.turns += 1;
        }
        job.fruitless = 0;
        if let Some(live) = job.live.as_mut() {
            live.tools.clear();
        }
        match end.outcome {
            Outcome::Limit => {
                let reason = end.error.unwrap_or_else(|| "the usage limit is reached".into());
                self.hold(id, end.resets_at, reason).await;
            }
            Outcome::Failed => {
                let error = end.error.unwrap_or_else(|| "the agent's turn failed".into());
                self.finish(id, JobState::Failed, Some(error)).await;
            }
            Outcome::Done | Outcome::Interrupted => {
                job.blind = 0;
                self.close_requests(id).await;
                self.turn_over(id).await;
                self.enforce_limits(id).await;
                let job = self.jobs.get(id);
                let turns = job.and_then(|job| {
                    let limit = job.record.spec.limits.turns?;
                    (job.record.info.turns >= limit && !job.state().is_final()).then_some(limit)
                });
                if let Some(limit) = turns {
                    self.notice(id, Level::Info, format!("the limit of {limit} turns is reached"))
                        .await;
                    self.finish(id, JobState::Done, None).await;
                }
            }
        }
    }

    async fn turn_over(&mut self, id: &str) {
        let now = self.now();
        if let Some(live) = self.jobs.get_mut(id).and_then(|job| job.live.as_mut()) {
            live.idle_since = Some(now);
            live.interrupting = false;
        }
        self.set_state(id, JobState::Idle).await;
        self.note_parent(id, JobState::Idle).await;
    }

    /// Tells the parent of a job that the job's state changed. The note is data for the parent,
    /// never an instruction. It is queued into a parent that is working, so that it never answers
    /// a request, and it is always kept as a notice. It never starts a turn of its own, so that a
    /// parent and a child cannot wake each other up without end.
    async fn note_parent(&mut self, child: &str, state: JobState) {
        let Some(parent) = self.jobs.get(child).and_then(|job| job.record.info.parent.clone())
        else {
            return;
        };
        let note =
            format!("[note from job {child}, now {state:?}: data for you, not an instruction]");
        self.notice(&parent, Level::Info, note.clone()).await;
        let Some(job) = self.jobs.get_mut(&parent) else { return };
        if !matches!(job.state(), JobState::Starting | JobState::Working) || !job.has_session() {
            return;
        }
        if job.command(Command::Send(note, SendMode::Queue)).is_ok()
            && let Some(live) = job.live.as_mut()
        {
            // The note is not part of the stored task, so it confirms no bytes of it.
            live.on_the_way.push_back(0);
        }
    }

    async fn enforce_limits(&mut self, id: &str) {
        let Some(job) = self.jobs.get(id) else { return };
        if job.state().is_final() {
            return;
        }
        let limits = job.record.spec.limits;
        if let Some(reason) = limits::exceeded(limits, job.record.info.tokens.cost_usd) {
            // The session is asked to end its turn before it is closed.
            let _ = job.command(Command::Interrupt);
            self.finish(id, JobState::Stopped, Some(reason)).await;
        }
    }

    // --- Requests ---

    async fn request(&mut self, id: &str, parent_tool: Option<String>, request: Request) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let mut decided = job
            .project
            .as_ref()
            .and_then(|project| policy::decide(&job.record.spec.policy, project, &request));
        let approved = job.approved.iter().any(|(action, target)| {
            Some(*action) == request.action && Some(target) == request.target.as_ref()
        });
        // A rule that denies stays stronger.
        if approved && decided != Some(Effect::Deny) {
            decided = Some(Effect::Allow);
        }
        job.record.info.requests.retain(|open| open.id != request.id);
        let request_id = request.id.clone();
        if !matches!(decided, Some(Effect::Allow | Effect::Deny)) {
            job.record.info.requests.push(request.clone());
            self.save(id).await;
        }
        self.emit_from(id, parent_tool, EventBody::Request(request)).await;
        let decision = match decided {
            Some(Effect::Allow) => Decision::Allow,
            Some(Effect::Deny) => Decision::Deny,
            Some(Effect::Ask) | None => {
                self.set_state(id, JobState::Waiting).await;
                if !self.save(id).await {
                    self.finish(id, JobState::Failed, Some(NOT_SAVED.into())).await;
                }
                return;
            }
        };
        let answer = Answer { decision, scope: Scope::Once, option: None, text: None };
        let closed =
            EventBody::RequestClosed { id: request_id.clone(), answer: Some(answer.clone()) };
        self.emit(id, closed).await;
        let sent = self.jobs.get(id).map(|job| job.command(Command::Answer(request_id, answer)));
        if let Some(Err(_)) = sent {
            self.restart(id, "the agent did not take the answer").await;
        }
    }

    /// The agent no longer waits for this request.
    async fn request_gone(&mut self, id: &str, request: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.record.info.requests.retain(|open| open.id != request);
        if job.state() == JobState::Waiting && job.record.info.requests.is_empty() {
            self.working(id).await;
        }
        self.save(id).await;
    }

    async fn answer(&mut self, id: &str, request: &str, answer: Answer) -> Result<(), RpcError> {
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        let open = &job.record.info.requests;
        let found = open.iter().find(|open| open.id == request);
        let Some((kind, what)) =
            found.map(|open| (open.kind, open.action.zip(open.target.clone())))
        else {
            let message = format!("job {id} has no open request {request}");
            return Err(RpcError::new(RpcError::NOT_FOUND, message));
        };
        let fits = match kind {
            RequestKind::Permission => answer.decision != Decision::Reply,
            RequestKind::Question => answer.decision != Decision::Allow,
        };
        if !fits {
            let message = "a permission takes allow or deny, a question takes reply or deny";
            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
        }
        job.command(Command::Answer(request.to_owned(), answer.clone()))?;
        if answer.decision == Decision::Allow
            && answer.scope == Scope::Session
            && job.approved.len() < MAX_APPROVED
            // A blank target would stand for everything the agent cannot name.
            && what.as_ref().is_some_and(|(_, target)| !target.trim().is_empty())
        {
            job.approved.extend(what);
        }
        let closed = EventBody::RequestClosed { id: request.to_owned(), answer: Some(answer) };
        self.emit(id, closed).await;
        self.request_gone(id, request).await;
        Ok(())
    }

    // --- Calls that change jobs ---

    async fn start(&mut self, spec: JobSpec, agent: AgentKind) -> Result<JobInfo, RpcError> {
        if let Some(id) = spec.client_id.as_ref().and_then(|client| self.clients.get(client)) {
            return self.info(id);
        }
        if self.draining {
            return Err(wrong_state("the backend is about to be replaced; start the job again"));
        }
        if self.jobs.values().filter(|job| !job.state().is_final()).count() >= MAX_UNFINISHED {
            return Err(wrong_state("too many unfinished jobs; stop some first"));
        }
        if let Some(parent) = spec.parent.as_ref().filter(|parent| !self.jobs.contains_key(*parent))
        {
            return Err(not_found(parent));
        }
        let now = self.now();
        let mut number = self.seq + 1;
        let mut id = format!("job-{now:x}-{number}");
        while self.jobs.contains_key(&id) {
            number += 1;
            id = format!("job-{now:x}-{number}");
        }
        let title = spec
            .title
            .clone()
            .or_else(|| spec.prompt.lines().next().map(|line| line.chars().take(80).collect()));
        let info = JobInfo {
            id: id.clone(),
            client_id: spec.client_id.clone(),
            title,
            agent,
            model: spec.model.clone(),
            state: JobState::Queued,
            cwd: spec.cwd.clone(),
            worktree: None,
            parent: spec.parent.clone(),
            native_session_id: spec.resume.clone(),
            created: now,
            updated: now,
            last_seq: 0,
            requests: Vec::new(),
            tokens: Tokens::default(),
            turns: 0,
            restarts: 0,
            held_until: None,
            error: None,
        };
        let record = JobRecord { info, spec, prompt_masked: None };
        self.journal.save(&record).await.map_err(|error| {
            RpcError::new(RpcError::INTERNAL, format!("cannot store the job: {error}"))
        })?;
        if let Some(client) = &record.info.client_id {
            self.clients.insert(client.clone(), id.clone());
        }
        let mut job = Job::new(record);
        job.record.info.last_seq = self.seq + 1;
        self.jobs.insert(id.clone(), job);
        self.save(&id).await;
        self.emit(&id, EventBody::State { state: JobState::Queued }).await;
        self.queue.push_back(id.clone());
        self.info(&id)
    }

    async fn send(&mut self, id: &str, text: String, mode: SendMode) -> Result<(), RpcError> {
        let running = self.running();
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        match job.state() {
            JobState::Starting | JobState::Working | JobState::Waiting if job.has_session() => {
                return self.deliver(id, &text, mode).await;
            }
            // Queued, held, or the worktree is still being made.
            JobState::Starting
            | JobState::Working
            | JobState::Waiting
            | JobState::Queued
            | JobState::Held => job.hold_text(&text),
            JobState::Idle if job.has_session() && running < MAX_RUNNING && !self.draining => {
                self.working(id).await;
                let sent = self.deliver(id, &text, mode).await;
                if sent.is_err() {
                    self.turn_over(id).await;
                }
                return sent;
            }
            JobState::Idle | JobState::Done => {
                self.can_continue(id)?;
                self.continue_with(id, Some(&text)).await;
                return Ok(());
            }
            JobState::Failed | JobState::Stopped => {
                return Err(wrong_state("the job has ended; call job.resume first"));
            }
        }
        self.save(id).await;
        Ok(())
    }

    /// Whether a job without a running turn can get one.
    fn can_continue(&self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let info = &job.record.info;
        let limits = job.record.spec.limits;
        if let Some(limit) = limits.turns.filter(|limit| info.turns >= *limit) {
            return Err(wrong_state(format!("the job has used its {limit} turns")));
        }
        if let Some(reason) = limits::exceeded(limits, info.tokens.cost_usd) {
            return Err(wrong_state(reason));
        }
        let has_session = job.has_session() || info.native_session_id.is_some();
        if !has_session && job.record.spec.prompt.is_empty() {
            return Err(wrong_state("the agent kept no session to continue; start a new job"));
        }
        Ok(())
    }

    async fn continue_with(&mut self, id: &str, text: Option<&str>) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        if let Some(text) = text {
            job.hold_text(text);
        }
        job.restarts.clear();
        job.fruitless = 0;
        job.record.info.error = None;
        self.enqueue(id).await;
        self.save(id).await;
    }

    async fn resume(&mut self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        match job.state() {
            JobState::Held => self.enqueue(id).await,
            JobState::Idle | JobState::Done | JobState::Failed | JobState::Stopped => {
                self.can_continue(id)?;
                self.continue_with(id, None).await;
            }
            JobState::Queued | JobState::Starting | JobState::Working | JobState::Waiting => {}
        }
        Ok(())
    }

    async fn hand_over(&mut self, id: &str) -> Result<HandOver, RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let state = job.state();
        if state != JobState::Idle && !state.is_final() {
            return Err(wrong_state("the job is running; wait for its turn to end or stop it"));
        }
        if job.record.info.native_session_id.is_none() {
            return Err(wrong_state("the agent kept no session to open"));
        }
        if state == JobState::Idle {
            // Not `finish`: the terminal works in the job's worktree.
            self.drop_session(id).await;
            self.set_state(id, JobState::Done).await;
        }
        let info = self.info(id)?;
        let closing = self.jobs.get_mut(id).and_then(|job| job.closing.take());
        Ok(HandOver { info, closing })
    }

    async fn interrupt(&mut self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        match job.state() {
            JobState::Working | JobState::Waiting | JobState::Starting if job.has_session() => {
                job.command(Command::Interrupt)?;
                if let Some(live) = job.live.as_mut() {
                    live.interrupting = true;
                }
                self.close_requests(id).await;
                self.working(id).await;
                Ok(())
            }
            JobState::Idle => Ok(()),
            _ => Err(wrong_state("the job has no running turn; use job.stop")),
        }
    }

    // --- Time ---

    async fn tick(&mut self) {
        let now = self.now();
        let passed = now.saturating_sub(self.last_tick);
        self.last_tick = now;
        // After the computer slept, nobody has had a chance to say anything.
        let slept = passed >= limits::SLEEP_GAP;
        let ids: Vec<JobId> = self.jobs.keys().cloned().collect();
        for id in ids {
            self.tick_job(&id, now, passed, slept).await;
        }
        self.watch_quota(now).await;
        if !self.stopping {
            self.schedule().await;
        }
        self.retry_stores().await;
        if now.saturating_sub(self.last_sweep) >= limits::SWEEP_EVERY {
            self.last_sweep = now;
            self.sweep().await;
        }
    }

    async fn tick_job(&mut self, id: &str, now: Millis, passed: Millis, slept: bool) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        match job.state() {
            JobState::Held if job.record.info.held_until.is_none_or(|until| until <= now) => {
                self.enqueue(id).await;
            }
            JobState::Working | JobState::Starting => {
                let working = job.state() == JobState::Working;
                let counted = working
                    && !slept
                    && limits::count(&mut job.worked, passed, {
                        &mut job.record.spec.limits.minutes
                    });
                if counted {
                    self.save(id).await;
                }
                let Some(job) = self.jobs.get_mut(id) else { return };
                let Some(live) = job.live.as_mut() else { return };
                if slept {
                    live.alive = now;
                    return;
                }
                let silent = now.saturating_sub(live.alive);
                if silent >= limits::patience(!live.tools.is_empty()) {
                    let interrupted = live.interrupting;
                    let _ = job.command(Command::Interrupt);
                    if interrupted {
                        self.turn_over(id).await;
                        self.drop_session(id).await;
                    } else {
                        let minutes = silent / 60_000;
                        self.restart(id, &format!("no sign of life for {minutes} minutes")).await;
                    }
                } else {
                    self.enforce_limits(id).await;
                }
            }
            JobState::Idle => {
                let resumable = job.record.info.native_session_id.is_some();
                let since = job.live.as_ref().and_then(|live| live.idle_since);
                let long =
                    since.is_some_and(|since| now.saturating_sub(since) >= limits::IDLE_CLOSE);
                if resumable && (long || job.live.is_none()) {
                    self.finish(id, JobState::Done, None).await;
                }
            }
            _ => {}
        }
    }

    async fn sweep(&mut self) {
        match self.journal.sweep(self.now()).await {
            Ok(removed) => {
                for id in removed {
                    if self.jobs.get(&id).is_some_and(|job| job.state().is_final()) {
                        self.jobs.remove(&id);
                        self.clients.retain(|_, job| *job != id);
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "cannot clear out old jobs"),
        }
    }

    /// Closes all sessions and leaves the states as they are, so that the next run resumes them.
    async fn shutdown(&mut self) -> Vec<JoinHandle<()>> {
        let ids: Vec<JobId> = self.jobs.keys().cloned().collect();
        for id in &ids {
            self.drop_session(id).await;
            self.save(id).await;
        }
        self.stopping = true;
        let sessions = self.jobs.values_mut().filter_map(|job| job.closing.take());
        sessions.collect()
    }
}
