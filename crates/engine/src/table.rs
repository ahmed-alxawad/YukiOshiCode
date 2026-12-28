//! The job table: one task owns all jobs and takes one message at a time, so no two callers can
//! see it half changed. It never waits for an agent or for git, only for the store's queue.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use yukioshi_agent_protocol::*;
use yukioshi_agent_router::{
    Admission, DEFAULT_RESERVE, admit, check_every, warning, warning_due, warning_level,
};

use crate::sweep_guard::SweepGuard;
use crate::{
    Parts,
    approvals::{self, Approval},
    family::{self, Family},
    history::History,
    journal::Journal,
    limits, memory, params, policy,
    session::*,
    text::Lines,
    worktree,
};

mod turn_policy;

pub const MAX_RUNNING: usize = 8;
/// The working time that a restart may lose is less than this many milliseconds: the record is
/// saved each time this much more of it has been counted.
const WORKED_SAVE_STEP: Millis = 10_000;
/// From this many turns on, the user is told once that a fresh session may be better.
const LONG_SESSION_TURNS: u32 = 30;
const MAX_UNFINISHED: usize = 1000;
/// A held job's saved clock is kept this fresh, so that a restart can tell that the clock was set back.
const HOLD_CLOCK_EVERY: Millis = 60_000;
/// Refuses a start under a job that is being stopped.
const STOP_WANTED: &str = "a stop is wanted for this job or for a job above it; a new job cannot \
    start under it, so ask again once the stop is done";
const MAX_APPROVED: usize = 1000;
/// Tool output and messages beyond this are cut before they are stored.
const MAX_EVENT_TEXT: usize = 1024 * 1024;
const INBOX: usize = 1024;
const CONTINUE: &str = "The previous turn was cut off. Continue the task where you left it, and \
                        check what is already done before you repeat a step.";
/// What a resumed job gets when no new text is waiting and its last turn was not cut off.
const GO_ON: &str = "Continue with the task.";
const MASK_MARK: &str = "[REDACTED:";
/// The reason a job shows while it waits for its text: only a masked copy of the text was stored.
const TEXT_HELD: &str = "contains a hidden value, please send the text again";
const NOT_SAVED: &str = "the job could not be stored; check the free space on the disk";
const NOT_STORED: &str = "the job's state could not be stored; the backend keeps trying";
const PARENT_ENDED: &str = "the parent job ended, so this child job was stopped";
const NO_TOOLS: &str = "the job tools are not on in this backend; start the job without them";
/// Put before a text that the last backend may already have given to the agent, when the agent's
/// session is known. The agent is asked to look at the state of the files first.
const REPEAT_NOTE: &str = "The connection broke while this message was delivered. Do not repeat \
    work already done; check the state of the files first.\n\n";
const REPEAT_NOTICE: &str = "the connection broke while a message was delivered; it is sent once \
    more, with a note that asks the agent to check the files first";
const NOT_SENT_UNSAVED: &str = "the message could not be stored, so it was not sent; try again";
const REPEAT_HELD: &str = "the connection broke again while the same message was delivered, so it \
    is not sent again by itself; resume the job to send it once more";

type Answered<T> = oneshot::Sender<Result<T, RpcError>>;

/// A child that the job tools started: its id and secret were chosen before the table saw it.
pub struct ChildStart {
    pub id: JobId,
    pub secret: String,
}

pub enum Call {
    Start(Box<(JobSpec, AgentKind, Option<ChildStart>)>, Answered<JobInfo>),
    /// Turns the job tools on. Only the backend's own start does this, once.
    AttachFamily(Arc<Family>, oneshot::Sender<()>),
    /// The secret of a job that has job tools, to hand to its agent.
    ToolsSecret(JobId, oneshot::Sender<Option<String>>),
    /// The job that a folder's client id stands for.
    ByClientId(PathBuf, String, oneshot::Sender<Option<JobInfo>>),
    Send(JobId, String, SendMode, Option<Policy>, bool, Answered<JobInfo>),
    /// A follow-up from one of the job tools. Refused while the job waits for the user, in the
    /// same step as the send, so that a job that starts waiting in between is refused too.
    JobSend(JobId, String, Answered<JobInfo>),
    Answer(JobId, String, Answer, Answered<JobInfo>),
    Interrupt(JobId, Answered<JobInfo>),
    Stop(JobId, Answered<JobInfo>),
    Resume(JobId, Option<Policy>, bool, Answered<JobInfo>),
    /// Lets go of a job's session, so that a terminal can take it.
    HandOver(JobId, Answered<HandOver>),
    Get(Vec<JobId>, Answered<Vec<JobInfo>>),
    List(params::List, oneshot::Sender<Result<Vec<JobInfo>, RpcError>>),
    /// The sessions YukiOshi remembers for a folder and agent, the newest first.
    Sessions(AgentKind, PathBuf, oneshot::Sender<Vec<SessionMemory>>),
    /// The highest event number, and the last one of each job.
    Heads(oneshot::Sender<(u64, Vec<(JobId, u64)>)>),
    Finish(oneshot::Sender<()>),
    Shutdown(oneshot::Sender<Vec<JoinHandle<()>>>),
    Tick(oneshot::Sender<()>),
    /// The safety settings became stricter: the open sessions are closed and reopen under them.
    Tightened(oneshot::Sender<()>),
    /// The safety settings became looser: nothing closes, but the queue is looked at again at once.
    Relaxed(oneshot::Sender<()>),
    /// Pauses (`true`) or resumes the job queue. The answer is the state now; it changes only once saved.
    Pause(bool, Answered<bool>),
    /// Changes a job's title only. The answer is the job after the change.
    Rename(JobId, String, Answered<JobInfo>),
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
    /// The level a terminal of the job gets: the running policy, or the narrower of it and the one
    /// waiting to take its place.
    pub policy: Policy,
    /// Holds the job's terminal claim until the caller drops it: once the terminal has its record,
    /// or has failed to open.
    pub claim: TerminalClaim,
}

/// The jobs whose terminal is being opened. The table refuses a send or a resume of these, and the
/// claim is taken in the same step as the hand-over, so no send can slip in between.
type Claims = Arc<Mutex<HashSet<JobId>>>;

fn lock_claims(claims: &Claims) -> MutexGuard<'_, HashSet<JobId>> {
    claims.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A job's terminal claim. Dropping it releases the job.
pub struct TerminalClaim {
    claims: Claims,
    job: JobId,
}

impl Drop for TerminalClaim {
    fn drop(&mut self) {
        lock_claims(&self.claims).remove(&self.job);
    }
}

/// A handle to the task.
#[derive(Clone)]
pub struct Table {
    inbox: mpsc::Sender<Message>,
    parts: Arc<Parts>,
    journal: Journal,
    /// Jobs that run at once. Shared with the backend, which changes it when the user's settings change.
    limit: Arc<AtomicUsize>,
    /// Whether the job queue is paused. Shared with the actor, which reads it when it starts jobs.
    paused: Arc<AtomicBool>,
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
        let (records, seq, sessions, queue_paused, sweep_mark) =
            tokio::task::spawn_blocking(move || {
                let (records, seq) = store.load()?;
                // An unreadable queue state keeps the queue paused: it must not start jobs by mistake.
                let queue_paused = store.queue_paused().unwrap_or_else(|error| {
                    tracing::error!(%error, "cannot read the queue state: the queue stays paused");
                    true
                });
                let sweep_mark = store.sweep_mark().map_or_else(
                    |error| {
                        tracing::warn!(%error, "cannot read when the last sweep was");
                        None
                    },
                    Some,
                );
                Ok::<_, StoreError>((
                    records,
                    seq,
                    saved_sessions(&*store),
                    queue_paused,
                    sweep_mark,
                ))
            })
            .await
            .map_err(|error| StoreError::Io(std::io::Error::other(error)))??;
        let (inbox, queue) = mpsc::channel(INBOX);
        let (changed, changed_rx) = watch::channel(0);
        let (busy, busy_rx) = watch::channel(false);
        let (drained, drained_rx) = watch::channel(false);
        let limit = Arc::new(AtomicUsize::new(parts.max_running));
        let claims: Claims = Arc::default();
        let paused = Arc::new(AtomicBool::new(queue_paused));
        let mut actor = Actor {
            parts: parts.clone(),
            journal: journal.clone(),
            limit: limit.clone(),
            paused: paused.clone(),
            claims,
            inbox: inbox.downgrade(),
            jobs: HashMap::new(),
            parked: HashMap::new(),
            clients: HashMap::new(),
            queue: VecDeque::new(),
            last_read: HashMap::new(),
            warned: HashMap::new(),
            seq,
            draining: false,
            stopping: false,
            last_tick: parts.clock.now(),
            last_sweep: 0,
            sweep_guard: SweepGuard::new(
                sweep_mark,
                !records.is_empty(),
                parts.clock.now(),
                parts.clock.running(),
            ),
            sessions,
            family: None,
            changed,
            busy,
            drained,
        };
        actor.restore(records).await?;
        tokio::spawn(actor.run(queue));
        Ok(Self {
            inbox,
            parts,
            journal,
            limit,
            paused,
            changed: changed_rx,
            busy: busy_rx,
            drained: drained_rx,
        })
    }

    /// The number of jobs that run at once. Changing it takes effect at the next start.
    pub fn limit(&self) -> Arc<AtomicUsize> {
        self.limit.clone()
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

    /// Whether the job queue is paused.
    pub fn queue_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Pauses or resumes the job queue. The answer is the state now.
    pub async fn set_queue_paused(&self, paused: bool) -> Result<bool, RpcError> {
        self.ask(|reply| Call::Pause(paused, reply)).await?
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
    /// Turns sent into the session that have not ended yet, queued ones included.
    open_turns: u32,
    /// The agent has opened the session. Until then no text has gone to it.
    opened: bool,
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
    /// What the user approved for the rest of the session. Gone when the session closes, when the
    /// job is reopened and when its policy changes. Not kept over a restart: then it asks again.
    approved: Vec<Approval>,
    /// What each open request would be approved as, by request id, judged when it was asked.
    asked: HashMap<String, Approval>,
    /// The policy the session reopens with once the running turn ends.
    next_policy: Option<Policy>,
    /// The last save of the record failed, so the store has an older state. Retried every tick.
    unsaved: bool,
    /// The user asked to stop the job, and the store has not taken the stop yet.
    stop_wanted: bool,
    /// The session is closed when its turn ends, and reopened under the settings in force, which have become stricter.
    reopen_settings: bool,
    /// The last turn was cut off: the agent stopped, was restarted or was interrupted in it, and no
    /// turn has ended since. Only then does the next session say so.
    cut: bool,
    /// A message was held for a running session while the queue was paused. It goes in when the
    /// turn ends, through the queue.
    held_by_pause: bool,
}

impl Job {
    fn new(record: JobRecord) -> Self {
        let worked = record.worked;
        let next_policy = record.next_policy.clone();
        let cut = record.cut;
        Self {
            record,
            project: None,
            generation: 0,
            live: None,
            closing: None,
            worked,
            restarts: VecDeque::new(),
            fruitless: 0,
            blind: 0,
            approved: Vec::new(),
            asked: HashMap::new(),
            next_policy,
            unsaved: false,
            stop_wanted: false,
            reopen_settings: false,
            cut,
            held_by_pause: false,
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
    claims: Claims,
    limit: Arc<AtomicUsize>,
    /// Whether the job queue is paused, shared with the handle.
    paused: Arc<AtomicBool>,
    inbox: mpsc::WeakSender<Message>,
    jobs: HashMap<JobId, Job>,
    /// The last event number of each finished job that has left memory. The store has the job.
    parked: HashMap<JobId, u64>,
    /// The job of each client id, per folder: the same id in another folder is another job.
    clients: HashMap<(PathBuf, String), JobId>,
    queue: VecDeque<JobId>,
    /// When each agent's quota was last read again, and the low level last told to the user.
    last_read: HashMap<AgentKind, Millis>,
    warned: HashMap<AgentKind, f32>,
    seq: u64,
    draining: bool,
    stopping: bool,
    last_tick: Millis,
    last_sweep: Millis,
    sweep_guard: SweepGuard,
    /// The sessions each folder had, per agent. Kept apart from the jobs, which the sweep deletes.
    sessions: Vec<SessionMemory>,
    /// The job tools, once the backend turned them on.
    family: Option<Arc<Family>>,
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
/// The policy a job runs with from now on: the one the client sent with this call. Without one,
/// the stricter of the stored policy and the default.
fn current_policy(stored: &Policy, sent: Option<Policy>) -> Policy {
    sent.unwrap_or_else(|| Policy::strictest(stored, &Policy::default()))
}

/// The policy a `start` sends to the job it continues. A start without a policy has the default
/// one; that is not sent, so that the running policy only ever narrows.
fn sent_policy(policy: &Policy) -> Option<Policy> {
    (*policy != Policy::default()).then(|| policy.clone())
}

fn foreign_session(id: &str) -> String {
    format!("this folder has no session {id}; pick one of its sessions")
}

fn in_use(owner: &str) -> String {
    format!("that session is in use by job {owner}; wait for it, or start with a fresh session")
}

/// Moves a held job's hold back by the amount the clock was set back since the hold was saved, so
/// that the hold keeps the time it had left. Then the saved clock is the clock now.
fn align_hold(record: &mut JobRecord, now: Millis) {
    if record.info.state != JobState::Held || record.info.held_until.is_none() {
        record.held_clock = None;
        return;
    }
    let back = record.held_clock.and_then(|saved| saved.checked_sub(now)).filter(|back| *back > 0);
    if let Some(back) = back {
        record.info.held_until = record.info.held_until.map(|until| until.saturating_sub(back));
    }
    record.held_clock = Some(now);
}

/// The finished jobs that have been quiet for `limits::EVICT_AFTER` and hold nothing that the store
/// does not have yet.
fn quiet_finished(jobs: &HashMap<JobId, Job>, now: Millis) -> Vec<JobId> {
    jobs.iter()
        .filter(|(_, job)| {
            job.state().is_final()
                && job.live.is_none()
                // A session's closing task that has ended holds nothing that eviction would keep.
                && job.closing.as_ref().is_none_or(JoinHandle::is_finished)
                && !job.unsaved
                && !job.stop_wanted
                // Updated in the future means that the clock was set back: waiting for it to
                // catch up would keep the job in memory for as long as it went back.
                && now
                    .checked_sub(job.record.info.updated)
                    .is_none_or(|quiet| quiet >= limits::EVICT_AFTER)
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// The text a session starts or goes on with. The note that a turn was cut off is only for a turn
/// that really was cut off; a resumed job without new text gets a plain go-on.
fn to_send(waiting: &str, cut: bool) -> String {
    let text = waiting.trim_start_matches('\n');
    match (text.is_empty(), cut) {
        (false, _) => text.to_owned(),
        (true, true) => CONTINUE.to_owned(),
        (true, false) => GO_ON.to_owned(),
    }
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
        // The sessions of the jobs that run or wait for a start are kept.
        let busy: HashSet<JobId> = records
            .iter()
            .filter(|record| is_running(record.info.state) || record.info.state == JobState::Queued)
            .map(|record| record.info.id.clone())
            .collect();
        let saved = records.iter().map(|record| record.info.last_seq).max();
        self.seq = self.seq.max(saved.unwrap_or(0));
        for record in records {
            let id = record.info.id.clone();
            if let Some(client) = &record.info.client_id {
                self.clients.insert((record.info.cwd.clone(), client.clone()), id.clone());
            }
            if let Some(session) = record.info.native_session_id.clone()
                && record.info.parent.is_none()
            {
                let entry = SessionMemory {
                    agent: record.info.agent,
                    folder: record.info.cwd.clone(),
                    session,
                    job: id.clone(),
                    created: record.info.created,
                };
                memory::remember_protecting(&mut self.sessions, entry, &|known| {
                    busy.contains(&known.job)
                });
            }
            let mut job = Job::new(record);
            let state = job.state();
            // Nothing says which policy the client wants now, so the job takes the stricter one.
            if matches!(
                state,
                JobState::Queued | JobState::Starting | JobState::Working | JobState::Waiting
            ) {
                job.record.spec.policy =
                    Policy::strictest(&job.record.spec.policy, &Policy::default());
            }
            // A policy that waited for the running turn is not lost over a restart: the stricter
            // of it and the stored one counts.
            if let Some(next) = job.next_policy.take() {
                job.record.spec.policy = Policy::strictest(&next, &job.record.spec.policy);
                job.record.info.network = job.record.spec.policy.network;
            }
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
            self.jobs.insert(id.clone(), job);
            // Only a masked copy of the text is left, so nothing is sent: the job waits for the
            // user to send the text again. This holds whatever state the job was in.
            if masked && !state.is_final() {
                self.close_requests(&id).await;
                self.wait_for_text(&id).await;
                continue;
            }
            match state {
                JobState::Idle => self.set_state(&id, JobState::Done).await,
                JobState::Queued => self.queue.push_back(id),
                JobState::Starting | JobState::Working | JobState::Waiting => {
                    self.restore_running(&id).await;
                }
                // Saved again so that the hold is moved back if the clock was set back meanwhile.
                JobState::Held => {
                    self.save(&id).await;
                }
                JobState::Done | JobState::Failed | JobState::Stopped => {}
            }
        }
        self.schedule().await;
        self.publish_flags();
        Ok(())
    }

    async fn restore_running(&mut self, id: &str) {
        // The turn was running when the backend stopped.
        if let Some(job) = self.jobs.get_mut(id) {
            job.cut = true;
        }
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

    /// A new job id that no job has.
    fn new_id(&self) -> JobId {
        let now = self.now();
        let mut number = self.seq + 1;
        let mut id = format!("job-{now:x}-{number}");
        while self.jobs.contains_key(&id) {
            number += 1;
            id = format!("job-{now:x}-{number}");
        }
        id
    }

    /// Whether the backend knows the session from a folder other than `folder`, in its memory or
    /// in a job.
    fn known_elsewhere(&self, session: &str, folder: &Path) -> bool {
        self.sessions.iter().any(|known| known.session == session && known.folder != folder)
            || self.jobs.values().any(|job| {
                let info = &job.record.info;
                info.native_session_id.as_deref() == Some(session) && info.cwd != folder
            })
    }

    /// The job that the spec's client id already stands for in its folder.
    fn client_job(&self, spec: &JobSpec) -> Option<JobId> {
        let client = spec.client_id.clone()?;
        self.clients.get(&(spec.cwd.clone(), client)).cloned()
    }

    fn is_current(&self, job: &str, generation: u64) -> bool {
        !self.stopping && self.jobs.get(job).is_some_and(|job| job.generation == generation)
    }

    fn publish_flags(&mut self) {
        let busy = self.jobs.values().any(|job| job.state().keeps_backend_alive());
        self.busy.send_if_modified(|old| std::mem::replace(old, busy) != busy);
        let running: Vec<(String, AgentKind)> = self
            .jobs
            .values()
            .filter(|job| job.state().keeps_backend_alive())
            .map(|job| (job.record.info.id.clone(), job.record.info.agent))
            .collect();
        self.parts.known.watch.set_running(running);
        let running = self
            .jobs
            .values()
            .any(|job| matches!(job.state(), JobState::Starting | JobState::Working));
        let drained = self.draining && !running;
        self.drained.send_if_modified(|old| std::mem::replace(old, drained) != drained);
    }

    async fn call(&mut self, call: Call) {
        self.load_for(&call).await;
        // A caller that went away does not undo what it asked for.
        match call {
            Call::Start(start, reply) => {
                let (spec, agent, child) = *start;
                drop(reply.send(self.start(spec, agent, child).await));
            }
            Call::AttachFamily(family, reply) => {
                self.family = Some(family);
                let _ = reply.send(());
            }
            Call::ToolsSecret(job, reply) => {
                let secret = self.family.as_ref().and_then(|family| family.secret(&job));
                drop(reply.send(secret));
            }
            Call::ByClientId(folder, client, reply) => {
                let info = self.clients.get(&(folder, client)).and_then(|id| self.info(id).ok());
                drop(reply.send(info));
            }
            Call::Send(job, text, mode, policy, widen, reply) => {
                let policy = self.kept_level(&job, policy, widen);
                let done = match self.refuse_claimed(&job) {
                    Ok(()) => self.send(&job, text, mode, policy).await,
                    Err(refused) => Err(refused),
                };
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::JobSend(job, text, reply) => {
                let done = match self.refuse_claimed(&job) {
                    Ok(()) => self.job_send(&job, text).await,
                    Err(refused) => Err(refused),
                };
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
            Call::Resume(job, policy, widen, reply) => {
                let policy = self.kept_level(&job, policy, widen);
                let done = match self.refuse_claimed(&job) {
                    Ok(()) => self.resume(&job, policy).await,
                    Err(refused) => Err(refused),
                };
                drop(reply.send(done.and_then(|()| self.info(&job))));
            }
            Call::HandOver(job, reply) => drop(reply.send(self.hand_over(&job).await)),
            Call::Get(jobs, reply) => {
                drop(reply.send(jobs.iter().map(|job| self.info(job)).collect()));
            }
            Call::List(page, reply) => drop(reply.send(self.list(page).await)),
            Call::Sessions(agent, folder, reply) => {
                let found = memory::of_folder(&self.sessions, agent, &folder);
                drop(reply.send(found.into_iter().cloned().collect()));
            }
            Call::Heads(reply) => {
                let jobs = self
                    .jobs
                    .iter()
                    .map(|(id, job)| (id.clone(), job.record.info.last_seq))
                    .chain(self.parked.iter().map(|(id, seq)| (id.clone(), *seq)))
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
            Call::Tightened(reply) => {
                self.tighten().await;
                let _ = reply.send(());
            }
            Call::Relaxed(reply) => {
                let _ = reply.send(());
            }
            Call::Pause(paused, reply) => {
                drop(reply.send(self.set_queue_paused(paused).await));
            }
            Call::Rename(job, title, reply) => {
                drop(reply.send(self.rename(&job, title).await));
            }
        }
    }

    /// Changes a job's title. The stored and the live title are the masked copy, and the change is
    /// stored before it is shown: a store that refuses it changes nothing.
    async fn rename(&mut self, id: &str, title: String) -> Result<JobInfo, RpcError> {
        let title = self.parts.store.masked_text(&title);
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let mut record = job.record.clone();
        record.info.title = Some(title.clone());
        record.spec.title = Some(title);
        if let Err(error) = self.journal.save(&record).await {
            let message = format!("cannot store the title: {error}");
            return Err(RpcError::new(RpcError::INTERNAL, message));
        }
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        job.record.info.title.clone_from(&record.info.title);
        job.record.spec.title.clone_from(&record.spec.title);
        Ok(job.record.info.clone())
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

    /// The jobs for `job.list`, oldest first unless the call asks for newest first. With a `limit`,
    /// one page of them: the store reads one record at a time and keeps only that many.
    async fn list(&self, page: params::List) -> Result<Vec<JobInfo>, RpcError> {
        page.check()?;
        let after = match (page.after, page.after_created) {
            (None, _) => None,
            // The caller gave the created time: the job itself need not be on record.
            (Some(id), Some(created)) => Some((created, id)),
            (Some(id), None) => {
                let created = match self.jobs.get(&id) {
                    Some(job) => job.record.info.created,
                    None => match self.journal.record(&id).await {
                        Ok(Some(record)) => record.info.created,
                        _ => {
                            let message = format!("there is no job {id} to list after");
                            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
                        }
                    },
                };
                Some((created, id))
            }
        };
        let (order, limit) = (page.order, page.limit.unwrap_or(usize::MAX));
        let query = PageQuery {
            after,
            order,
            states: page.state.unwrap_or_default(),
            prefix: page.prefix,
            // A job in memory is judged there, by its live state; the store does not list it.
            skip: self.jobs.keys().cloned().collect(),
            limit,
        };
        let mut jobs: Vec<JobInfo> = self
            .jobs
            .values()
            .filter(|job| page.all || !job.state().is_final())
            .filter(|job| query.matches(&job.record.info.id, job.state()))
            .map(|job| job.record.info.clone())
            .filter(|info| query.is_after((info.created, info.id.as_str())))
            .collect();
        if page.all {
            // The finished jobs that left memory are only in the store.
            match self.journal.page(query).await {
                Ok(records) => jobs.extend(records.into_iter().map(|record| record.info)),
                Err(error) => tracing::warn!(%error, "cannot list the stored jobs"),
            }
        }
        jobs.sort_by(|a, b| order.compare((a.created, a.id.as_str()), (b.created, b.id.as_str())));
        jobs.truncate(limit);
        Ok(jobs)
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
        let now = self.now();
        let Some(job) = self.jobs.get_mut(id) else { return false };
        align_hold(&mut job.record, now);
        job.record.next_policy = job.next_policy.clone();
        job.record.cut = job.cut;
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
        // A job that reaches its end counts once, with the tokens it used.
        let ended = (state.is_final() && !job.state().is_final()).then(|| {
            let info = &job.record.info;
            let t = info.tokens;
            (info.agent, info.model.clone(), t.input + t.output + t.cache_read + t.cache_write)
        });
        job.record.info.state = state;
        if state != JobState::Held && job.record.info.held_until.take().is_some() {
            // The reason for waiting says nothing about what follows.
            if !state.is_final() {
                job.record.info.error = None;
            }
        }
        // Saved with the number of the event below, which follows the record.
        job.record.info.last_seq = self.seq + 1;
        if let Some((agent, model, tokens)) = ended {
            self.parts.known.watch.job_done(&self.parts, id, agent, model, tokens);
        }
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
        let parent = self.jobs.get(id).and_then(|job| job.record.info.parent.clone());
        match parent {
            Some(parent) if state == JobState::Waiting => {
                let text = format!("job {id}, a child of job {parent}, {text}");
                self.notice(id, level, text).await;
                self.note_parent(id, state).await;
            }
            _ => self.notice(id, level, format!("job {id} {text}")).await,
        }
    }

    async fn close_requests(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.asked.clear();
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
        // Each start decides again; the adapter's note sets it.
        job.record.info.only_outer_sandbox = false;
        job.approved.clear();
        job.asked.clear();
        // The turn that a held message waited for is over with its session. The message stays in
        // the stored task and goes in with the next session, through the queue.
        job.held_by_pause = false;
        if let Some(session) = job.live.take().and_then(|live| live.session) {
            job.closing = Some(session.close());
        }
    }

    async fn finish(&mut self, id: &str, state: JobState, error: Option<String>) {
        let children = self.end_rights(id);
        self.finish_one(id, state, error).await;
        // Every child below the job, at any depth, was running when its rights ended with it.
        for child in children {
            self.finish_one(&child, JobState::Stopped, Some(PARENT_ENDED.to_owned())).await;
        }
    }

    /// Ends the job's rights, so its secret stops working. Returns the jobs below it that were
    /// still running, which the caller must end too.
    fn end_rights(&self, id: &str) -> Vec<JobId> {
        let Some(family) = &self.family else { return Vec::new() };
        family.end(&id.to_owned()).into_iter().filter(|child| child != id).collect()
    }

    /// Ends one job without its children, which `finish` ends after it.
    async fn finish_one(&mut self, id: &str, state: JobState, error: Option<String>) {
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
        let family = self.family.clone();
        let job_id = id.to_owned();
        let cleanup = tokio::spawn(async move {
            if let Some(closing) = closing {
                let _ = closing.await;
            }
            if let Some(family) = family {
                family.close(&job_id).await;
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

    /// Makes a job that has job tools ready for its children, and returns how its agent reaches
    /// them. A child keeps the rights the tools gave it; a job the user started gets its rights
    /// from its own settings.
    async fn open_tools(
        &mut self,
        id: &str,
        folder: &Path,
    ) -> Result<Option<JobToolsPlan>, String> {
        let Some(job) = self.jobs.get(id) else { return Ok(None) };
        let spec = &job.record.spec;
        if !spec.job_tools {
            return Ok(None);
        }
        let Some(family) = self.family.clone() else { return Err(NO_TOOLS.to_owned()) };
        let child = spec.parent.is_some();
        let grant = || family::root_grant(spec.policy.clone(), folder.to_path_buf(), spec.limits);
        family.prepare(&id.to_owned(), child, grant).await.map(Some)
    }

    fn running(&self) -> usize {
        self.jobs.values().filter(|job| is_running(job.state())).count()
    }

    fn queue_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    fn job_limit(&self) -> usize {
        self.limit.load(Ordering::SeqCst)
    }

    /// Saves the pause state, then puts it in force. Nothing changes when the save fails.
    async fn set_queue_paused(&mut self, paused: bool) -> Result<bool, RpcError> {
        let store = self.parts.store.clone();
        match tokio::task::spawn_blocking(move || store.save_queue_paused(paused)).await {
            Ok(Ok(())) => {
                self.paused.store(paused, Ordering::SeqCst);
                Ok(paused)
            }
            Ok(Err(error)) => {
                let message = format!("cannot save the queue state: {error}");
                Err(RpcError::new(RpcError::INTERNAL, message))
            }
            Err(error) => Err(RpcError::new(RpcError::INTERNAL, error.to_string())),
        }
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
            // A paused queue starts nothing: the waiting jobs keep their order until the resume.
            if self.draining || self.queue_paused() || self.running() >= self.job_limit() {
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
        // A restart starts the jobs before the job tools are switched on. A job that needs them
        // waits; the call that switches them on schedules again.
        if job.record.spec.job_tools && self.family.is_none() {
            self.queue.push_back(id.to_owned());
            return;
        }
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
        let reserve = self.reserve_of(id);
        match admit(left.map(|(left, _)| left), reserve, running) {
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
                // Without a reset time the hold looks the quota up, as a limit at a turn's end
                // does; otherwise a quota that never resets would hold the job again and again.
                let reset = left.and_then(|(_, reset)| reset).filter(|at| *at > now);
                self.hold(id, reset, reason).await;
            }
        }
    }

    /// The reserve of the job's own spec, else of the nearest parent that has one.
    fn reserve_of(&self, id: &str) -> f32 {
        let mut next = self.jobs.get(id);
        while let Some(job) = next {
            if let Some(reserve) = job.record.spec.reserve_percent {
                return reserve.clamp(0.0, 100.0);
            }
            next =
                job.record.info.parent.as_ref().and_then(|parent| self.jobs.get(parent.as_str()));
        }
        DEFAULT_RESERVE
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
            // The open session has the text it was given, confirmed or still on the way, and only
            // the rest goes in. The stored prompt keeps the given text when no native id drops it.
            let given = job
                .live
                .as_ref()
                .map_or(0, |live| live.delivered + live.on_the_way.iter().sum::<usize>());
            let rest = job.record.spec.prompt.get(given..).unwrap_or_default();
            let text = to_send(rest, job.cut);
            let length = rest.len();
            // An open mark is an earlier text the agent may not have heard of: the new mark keeps
            // its count, so that a crash loop at that text still ends in a hold.
            let repeats = job.record.delivering.map_or(0, |open| open.repeats);
            let mark = Delivering { text: job.record.spec.prompt.len() as u64, repeats };
            // The mark goes in the write of the working state, which is made before the text goes out:
            // when the store refuses that write, nothing does.
            let Some(job) = self.jobs.get_mut(id) else { return };
            let previous = job.record.delivering.replace(mark);
            if job.state() == JobState::Working {
                self.save(id).await;
            } else {
                self.working(id).await;
            }
            let saved = self.jobs.get(id).is_some_and(|job| !job.unsaved);
            if !saved {
                if let Some(job) = self.jobs.get_mut(id) {
                    job.record.delivering = previous;
                }
                return self.finish(id, JobState::Failed, Some(NOT_SAVED.into())).await;
            }
            let Some(job) = self.jobs.get_mut(id) else { return };
            if job.command(Command::Send(text, SendMode::Queue)).is_ok() {
                if let Some(live) = job.live.as_mut() {
                    live.on_the_way.push_back(length);
                    live.open_turns = live.open_turns.saturating_add(1);
                }
                self.working(id).await;
                return;
            }
            if let Some(job) = self.jobs.get_mut(id) {
                job.record.delivering = previous;
            }
            self.drop_session(id).await;
        }
        // Opening the session here would be a second program on it, while a terminal has it open.
        if self.open_in_terminal(id).await {
            let text = "its agent is still open in a terminal; send a message after it ends";
            self.notice(id, Level::Info, text).await;
            self.set_state(id, JobState::Idle).await;
            return;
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
        // The session opens with the policy that waited for the last one to end.
        if let Some(next) = job.next_policy.take() {
            job.record.spec.policy = next;
            job.record.info.network = job.record.spec.policy.network;
            job.approved.clear();
        }
        job.live = Some(Live {
            session: None,
            alive: now,
            tools: HashSet::new(),
            idle_since: None,
            base: job.record.info.tokens,
            interrupting: false,
            delivered: 0,
            on_the_way: VecDeque::new(),
            // The session starts with its turn, which the turn limit counts from the start.
            open_turns: 1,
            opened: false,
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
        let tools = match self.open_tools(id, &folder).await {
            Ok(tools) => tools,
            Err(reason) => return self.finish(id, JobState::Failed, Some(reason)).await,
        };
        let project = project_root(&folder);
        let adapter = self.jobs.get(id).and_then(|job| self.parts.adapter(job.record.info.agent));
        let Some(adapter) = adapter else {
            let reason = "this backend has no adapter for the agent".to_owned();
            return self.finish(id, JobState::Failed, Some(reason)).await;
        };
        let Some((mark, preface)) = self.text_mark(id).await else { return };
        if self.mark_sending(id, mark).await.is_err() {
            return self.finish(id, JobState::Failed, Some(NOT_SAVED.into())).await;
        }
        let inbox = self.inbox.clone();
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.project = Some(project);
        let cut = job.cut;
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
                resume_as: resume_mode(&record.spec, &record.info),
                instructions: None,
                job_tools: tools,
                isolation: record.spec.isolation,
            },
            first_text: format!("{preface}{}", to_send(text, cut)),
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
                if let Some(live) = self.jobs.get_mut(id).and_then(|job| job.live.as_mut()) {
                    live.opened = true;
                }
                if self.note_session(id, native_session_id).await {
                    let _ = stored.send(());
                }
            }
            Report::Delivered => self.delivered(id).await,
            Report::Failed(error) => self.failed(id, error).await,
            Report::Refused(error) => self.refused(id, error).await,
            Report::Gone => self.gone(id, "the agent ended".into()).await,
        }
    }

    /// False when the id could not be stored, which ends the job.
    async fn note_session(&mut self, id: &str, native: Option<String>) -> bool {
        let Some(job) = self.jobs.get_mut(id) else { return false };
        if native.is_none() || job.record.info.native_session_id == native {
            return true;
        }
        // A `continue` that the agent answers with another session went on as a copy, because the
        // remembered session may be open elsewhere. The user is told which one the job has now.
        let copied = job.record.spec.session == SessionChoice::Continue
            && job.record.info.native_session_id.is_some();
        job.record.info.native_session_id = native.clone();
        self.forget_delivered(id);
        let saved = self.save(id).await;
        if !saved {
            self.finish(id, JobState::Failed, Some(NOT_SAVED.into())).await;
        }
        self.remember_session(id).await;
        if saved && copied {
            let text = format!(
                "continued in a copy, because the session may be open elsewhere: the job now has session {}",
                native.unwrap_or_default()
            );
            self.notice(id, Level::Warning, text).await;
        }
        saved
    }

    /// Keeps the job's session in the folder's list, which the sweep does not delete.
    async fn remember_session(&mut self, id: &str) {
        let Some(job) = self.jobs.get(id) else { return };
        let info = &job.record.info;
        // A child's session is for its parent to steer, not for the folder's next job.
        if info.parent.is_some() {
            return;
        }
        let Some(session) = info.native_session_id.clone() else { return };
        let entry = SessionMemory {
            agent: info.agent,
            folder: info.cwd.clone(),
            session,
            job: info.id.clone(),
            created: info.created,
        };
        let busy: HashSet<JobId> = self
            .jobs
            .values()
            .filter(|job| is_running(job.state()) || job.state() == JobState::Queued)
            .map(|job| job.record.info.id.clone())
            .collect();
        memory::remember_protecting(&mut self.sessions, entry, &|known| busy.contains(&known.job));
        if let Err(error) = self.journal.save_sessions(self.sessions.clone()).await {
            let text = format!(
                "cannot remember this folder's session: {error}; a later continue may not find it"
            );
            self.notice(id, Level::Warning, text).await;
        }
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
            // The agent has confirmed every text it was given: no text is open any more.
            if live.on_the_way.is_empty() {
                job.record.delivering = None;
            }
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
        // An open mark is an earlier text the agent may not have heard of: the new mark keeps its
        // count, so that a crash loop at that text still ends in a hold.
        let repeats = job.record.delivering.map_or(0, |open| open.repeats);
        let mark = Delivering { text: job.record.spec.prompt.len() as u64, repeats };
        // The text is stored with its mark before it goes out. When the store refuses, nothing does.
        let Ok(previous) = self.mark_sending(id, mark).await else {
            if let Some(job) = self.jobs.get_mut(id) {
                job.record.spec.prompt.truncate(before);
            }
            return Err(RpcError::new(RpcError::INTERNAL, NOT_SENT_UNSAVED));
        };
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
                job.record.delivering = previous;
                self.save(id).await;
            }
        }
        sent
    }

    /// The mark of the next text when a session opens, and the preface it goes with. A mark that is
    /// still open means the last backend may have given the text to the agent. Without the agent's
    /// session the text is simply sent again. With it, the text goes once more, with a note, and a
    /// second such crash holds the job for the user. None when the job is held.
    async fn text_mark(&mut self, id: &str) -> Option<(Delivering, &'static str)> {
        let job = self.jobs.get(id)?;
        let text = job.record.spec.prompt.len() as u64;
        let native = job.record.info.native_session_id.is_some();
        let open = job.record.delivering;
        match open {
            None => Some((Delivering { text, repeats: 0 }, "")),
            Some(mark) if !native => Some((mark, "")),
            Some(mark) if mark.repeats == 0 => {
                self.notice(id, Level::Warning, REPEAT_NOTICE).await;
                Some((Delivering { repeats: 1, ..mark }, REPEAT_NOTE))
            }
            Some(_) => {
                self.drop_session(id).await;
                self.set_state(id, JobState::Idle).await;
                self.notice(id, Level::Warning, REPEAT_HELD).await;
                None
            }
        }
    }

    /// Stores the mark of a text before the text goes to the agent, and returns the mark it
    /// replaced. When the store refuses, the old mark is kept in memory and the text must not go.
    async fn mark_sending(&mut self, id: &str, mark: Delivering) -> Result<Option<Delivering>, ()> {
        let job = self.jobs.get_mut(id).ok_or(())?;
        let previous = job.record.delivering.replace(mark);
        if self.save(id).await {
            return Ok(previous);
        }
        if let Some(job) = self.jobs.get_mut(id) {
            job.record.delivering = previous;
        }
        Err(())
    }

    async fn failed(&mut self, id: &str, error: AgentError) {
        match error {
            AgentError::Limit { resets_at } => {
                self.hold(id, resets_at, error.to_string()).await;
            }
            AgentError::NotInstalled(_)
            | AgentError::SignedOut(_)
            | AgentError::Unsupported(_)
            | AgentError::SessionGone(_) => {
                self.finish(id, JobState::Failed, Some(error.to_string())).await;
            }
            _ => self.gone(id, error.to_string()).await,
        }
    }

    /// The agent would not open the session. A job that continues a session stops there and says
    /// how to start over, because retrying the same session would fail the same way.
    async fn refused(&mut self, id: &str, error: AgentError) {
        let Some(job) = self.jobs.get(id) else { return };
        let info = &job.record.info;
        let Some(session) = info.native_session_id.clone() else {
            return self.failed(id, error).await;
        };
        let lost_or_broken = matches!(
            error,
            AgentError::SessionGone(_)
                | AgentError::Exited(_)
                | AgentError::Protocol(_)
                | AgentError::Timeout(_)
                | AgentError::Io(_)
        );
        if !lost_or_broken {
            return self.failed(id, error).await;
        }
        if matches!(error, AgentError::SessionGone(_)) {
            memory::forget(&mut self.sessions, info.agent, &info.cwd, &session);
            if let Err(error) = self.journal.save_sessions(self.sessions.clone()).await {
                tracing::error!(job = %id, %error, "cannot store the forgotten session");
            }
        }
        let text = format!(
            "could not continue session {session}: {error}. Start again with a fresh session."
        );
        self.finish(id, JobState::Failed, Some(text)).await;
    }

    /// The session is lost. A job that was in a turn is restarted.
    async fn gone(&mut self, id: &str, reason: String) {
        let Some(job) = self.jobs.get(id) else { return };
        match job.state() {
            JobState::Starting | JobState::Working | JobState::Waiting => {
                if job.live.as_ref().is_some_and(|live| live.interrupting) {
                    self.abort_turn(id).await;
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
        job.cut = true;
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

    /// Holds a job until the user sends its text again. Its stored text was a masked copy, which is
    /// never sent. A hold for the quota always has a time; this one has none, which is how
    /// `waits_for_text` tells them apart.
    async fn wait_for_text(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.record.info.held_until = None;
        job.record.info.error = Some(TEXT_HELD.into());
        self.set_state(id, JobState::Held).await;
        self.save(id).await;
        self.notice(id, Level::Warning, TEXT_HELD).await;
    }

    /// Whether the job waits for its text again (see `wait_for_text`).
    fn waits_for_text(&self, id: &str) -> bool {
        self.jobs.get(id).is_some_and(|job| {
            job.state() == JobState::Held && job.record.info.held_until.is_none()
        })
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
            EventBody::Usage(report) => {
                self.parts.remember_usage(report.clone());
                self.parts.known.watch.event(&self.parts, report.clone());
            }
            // A limit message asks for a reading at once.
            EventBody::TurnEnd(end) if matches!(end.outcome, Outcome::Limit) => {
                if let Some(agent) = self.jobs.get(id).map(|job| job.record.info.agent) {
                    self.parts.known.watch.request_read(agent, self.parts.clock.running());
                }
            }
            EventBody::Tool(tool) => self.tool(id, &tool.id, tool.status),
            EventBody::Notice { text, .. } if text == ONLY_OUTER_NOTE => {
                if let Some(job) = self.jobs.get_mut(id) {
                    job.record.info.only_outer_sandbox = true;
                }
                self.save(id).await;
            }
            EventBody::Billing { billing } => {
                if let Some(job) = self.jobs.get_mut(id) {
                    job.record.info.billing = *billing;
                }
            }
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
        // Only a turn that ended with its answer is complete: any other ending cut it off.
        job.cut = end.outcome != Outcome::Done;
        job.fruitless = 0;
        if let Some(live) = job.live.as_mut() {
            live.tools.clear();
            live.open_turns = live.open_turns.saturating_sub(1);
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
                let long = self
                    .jobs
                    .get(id)
                    .is_some_and(|job| job.record.info.turns == LONG_SESSION_TURNS);
                if long {
                    let text = format!(
                        "this session has had {LONG_SESSION_TURNS} turns; a fresh session may be \
                         faster and cheaper"
                    );
                    self.notice(id, Level::Info, text).await;
                }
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
                self.reopen_waiting(id).await;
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
        // A message held while the turn ran goes in through the queue, which a pause may hold back.
        if self.jobs.get_mut(id).is_some_and(|job| std::mem::take(&mut job.held_by_pause)) {
            self.enqueue(id).await;
        }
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
        // While the queue is paused, the note waits for the parent's turn to end, then the queue,
        // as a message does (see `send_busy`): a paused queue starts no turn.
        let paused = self.queue_paused();
        let Some(job) = self.jobs.get_mut(&parent) else { return };
        if !matches!(job.state(), JobState::Starting | JobState::Working) || !job.has_session() {
            return;
        }
        if paused {
            job.hold_text(&note);
            job.held_by_pause = true;
            self.save(&parent).await;
            return;
        }
        if job.command(Command::Send(note, SendMode::Queue)).is_ok()
            && let Some(live) = job.live.as_mut()
        {
            // The note is not part of the stored task, so it confirms no bytes of it.
            live.on_the_way.push_back(0);
            // The note runs as a turn of its own, and the turn limit counts it while it is open.
            live.open_turns = live.open_turns.saturating_add(1);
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
        let asked = approvals::of_request(job.project.as_ref(), &request);
        let mut decided = job.project.as_ref().and_then(|project| {
            policy::decide_while_waiting(
                &job.record.spec.policy,
                job.next_policy.as_ref(),
                project,
                &request,
            )
        });
        // A rule that denies stays stronger than an approval.
        // While another policy waits, an approval given under the running one does not stand for
        // it: the request is asked again, and the approvals end with the reopening.
        let covered = match (&asked, job.project.as_ref()) {
            (Some(asked), Some(project)) if job.next_policy.is_none() => {
                approvals::covers(&job.approved, &job.record.spec.policy, project, asked)
            }
            _ => false,
        };
        if covered && decided != Some(Effect::Deny) {
            decided = Some(Effect::Allow);
        }
        job.record.info.requests.retain(|open| open.id != request.id);
        let request_id = request.id.clone();
        if !matches!(decided, Some(Effect::Allow | Effect::Deny)) {
            job.record.info.requests.push(request.clone());
            if let Some(asked) = asked {
                job.asked.insert(request_id.clone(), asked);
            }
            // The job is waiting before the request is announced: a client that reads the job on receiving the
            // request must see it waiting, not the state it had before.
            self.set_state(id, JobState::Waiting).await;
            let saved = self.save(id).await;
            self.emit_from(id, parent_tool, EventBody::Request(request)).await;
            if !saved {
                self.finish(id, JobState::Failed, Some(NOT_SAVED.into())).await;
            }
            return;
        }
        self.emit_from(id, parent_tool, EventBody::Request(request)).await;
        let decision = if decided == Some(Effect::Deny) { Decision::Deny } else { Decision::Allow };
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
        job.asked.remove(request);
        job.record.info.requests.retain(|open| open.id != request);
        if job.state() == JobState::Waiting && job.record.info.requests.is_empty() {
            self.working(id).await;
        }
        self.save(id).await;
    }

    async fn answer(&mut self, id: &str, request: &str, answer: Answer) -> Result<(), RpcError> {
        let job = self.jobs.get_mut(id).ok_or_else(|| not_found(id))?;
        let found = job.record.info.requests.iter().find(|open| open.id == request);
        let Some(kind) = found.map(|open| open.kind) else {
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
        // Only what was asked as a place can be remembered: a blank target is never approved.
        let asked = job.asked.remove(request);
        let session_allow = answer.decision == Decision::Allow && answer.scope == Scope::Session;
        if let Some(asked) = asked.filter(|_| session_allow && job.approved.len() < MAX_APPROVED) {
            job.approved.push(asked);
        }
        let closed = EventBody::RequestClosed { id: request.to_owned(), answer: Some(answer) };
        self.emit(id, closed).await;
        self.request_gone(id, request).await;
        Ok(())
    }

    // --- Calls that change jobs ---

    /// The job that is using this agent session now, other than `except`: one with a session open
    /// or one that is about to open it, or one a terminal hand-over has claimed. A session has one
    /// writer at a time.
    fn claimed_by(&self, session: &str, except: &str) -> Option<&str> {
        let claims = lock_claims(&self.claims);
        self.jobs
            .values()
            .find(|job| {
                let info = &job.record.info;
                info.id != except
                    && info.native_session_id.as_deref() == Some(session)
                    && (job.live.is_some()
                        || claims.contains(info.id.as_str())
                        || matches!(
                            job.state(),
                            JobState::Queued
                                | JobState::Starting
                                | JobState::Working
                                | JobState::Waiting
                        ))
            })
            .map(|job| job.record.info.id.as_str())
    }

    /// The agent session a new job takes: the one it names, or the one its folder had last. Fresh
    /// takes none.
    fn chosen_session(&self, spec: &JobSpec, agent: AgentKind) -> Result<Option<String>, RpcError> {
        match &spec.session {
            SessionChoice::Continue => match &spec.resume {
                // A session of another folder that the backend knows is never taken. An unknown
                // one is taken only because the caller named it.
                Some(resume) if self.known_elsewhere(resume, &spec.cwd) => {
                    let message = format!("session {resume} belongs to another folder");
                    Err(RpcError::new(RpcError::INVALID_PARAMS, message))
                }
                Some(resume) => Ok(Some(resume.clone())),
                None => {
                    let remembered = memory::remembered(&self.sessions, agent, &spec.cwd);
                    Ok(remembered.map(str::to_owned))
                }
            },
            SessionChoice::Fresh if spec.resume.is_some() => {
                let message = "a fresh session cannot also name a session to resume";
                Err(RpcError::new(RpcError::INVALID_PARAMS, message))
            }
            SessionChoice::Fresh => Ok(None),
            SessionChoice::Pick(id) | SessionChoice::Fork(id) | SessionChoice::Take(id) => {
                if spec.resume.as_ref().is_some_and(|resume| resume != id) {
                    let message = "the picked session and the session to resume differ";
                    return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
                }
                if !memory::holds(&self.sessions, agent, &spec.cwd, id) {
                    return Err(RpcError::new(RpcError::INVALID_PARAMS, foreign_session(id)));
                }
                Ok(Some(id.clone()))
            }
        }
    }

    /// The job that is using the session its folder had last, when `continue` asks for it: the
    /// text goes to that job instead of starting another one on the same session.
    /// Whether a stop is wanted for this job or for a job above it, at any depth. Such a job takes
    /// no new job and no new turn of a child; the stop is kept until it is stored.
    fn stop_wanted_above(&self, id: &str) -> bool {
        let mut next = Some(id.to_owned());
        let mut steps = 0;
        while let Some(current) = next.take() {
            let Some(job) = self.jobs.get(&current) else { break };
            if job.stop_wanted {
                return true;
            }
            steps += 1;
            if steps > self.jobs.len() {
                break;
            }
            next = job.record.info.parent.clone();
        }
        false
    }

    fn busy_remembered(&self, spec: &JobSpec, agent: AgentKind) -> Option<String> {
        if spec.session != SessionChoice::Continue || spec.resume.is_some() {
            return None;
        }
        let session = memory::remembered(&self.sessions, agent, &spec.cwd)?;
        self.claimed_by(session, "").map(str::to_owned)
    }

    /// Sends the text of a `continue` to the job that holds the folder's session, as its next
    /// message. The answer is that job, so that the client can say where the text went.
    async fn continue_busy(&mut self, owner: String, spec: JobSpec) -> Result<JobInfo, RpcError> {
        // The running job keeps the isolation it started with. A request for a stricter one is
        // refused here, never sent to a job that runs less isolated.
        let running =
            self.jobs.get(&owner).map(|job| job.record.spec.isolation).unwrap_or_default();
        if spec.isolation > running {
            return Err(wrong_state(
                "the job that holds this folder's session runs in the sandbox; start a new job \
                 with isolation docker",
            ));
        }
        if !spec.prompt.trim().is_empty() {
            self.send(&owner, spec.prompt, SendMode::Queue, sent_policy(&spec.policy)).await?;
        }
        self.info(&owner)
    }

    async fn start(
        &mut self,
        mut spec: JobSpec,
        agent: AgentKind,
        child: Option<ChildStart>,
    ) -> Result<JobInfo, RpcError> {
        if let Some(id) = self.client_job(&spec) {
            return self.info(&id);
        }
        if self.draining {
            return Err(wrong_state("the backend is about to be replaced; start the job again"));
        }
        if let Some(owner) = self.busy_remembered(&spec, agent) {
            if self.stop_wanted_above(&owner) {
                return Err(wrong_state(STOP_WANTED));
            }
            // The text goes to the owner as a send, which the claim must refuse as well.
            self.refuse_claimed(&owner)?;
            return self.continue_busy(owner, spec).await;
        }
        if self.jobs.values().filter(|job| !job.state().is_final()).count() >= MAX_UNFINISHED {
            return Err(wrong_state("too many unfinished jobs; stop some first"));
        }
        if let Some(parent) = spec.parent.as_ref().filter(|parent| !self.jobs.contains_key(*parent))
        {
            return Err(not_found(parent));
        }
        // A stop that is wanted for the parent, or for any job above it, ends the children too. A
        // child started now would outlive that stop, so it is refused as soon as the stop is wanted.
        if spec.parent.as_deref().is_some_and(|parent| self.stop_wanted_above(parent)) {
            return Err(wrong_state(STOP_WANTED));
        }
        // A child never gets wider rights than its parent has now, even when its grant was made
        // before the parent's policy became stricter.
        if let Some(parent) = spec.parent.as_ref().and_then(|parent| self.jobs.get(parent)) {
            spec.policy = policy::narrow(&spec.policy, &parent.record.spec.policy);
            // A child is never less isolated than its parent: Docker of the parent is Docker here.
            spec.isolation = spec.isolation.max(parent.record.spec.isolation);
            if let Some(waiting) = &parent.next_policy {
                spec.policy = policy::narrow(&spec.policy, waiting);
            }
        }
        spec.resume = self.chosen_session(&spec, agent)?;
        if let Some(owner) = spec.resume.as_deref().and_then(|s| self.claimed_by(s, "")) {
            return Err(wrong_state(in_use(owner)));
        }
        let now = self.now();
        let id = match &child {
            Some(child) if self.jobs.contains_key(&child.id) => {
                return Err(wrong_state(format!("job {} exists already", child.id)));
            }
            Some(child) => child.id.clone(),
            None => self.new_id(),
        };
        if child.is_some() && self.family.is_none() {
            return Err(wrong_state(NO_TOOLS));
        }
        spec.isolation = spec.isolation.max(self.parts.isolation_floor);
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
            billing: Billing::Unknown,
            turns: 0,
            restarts: 0,
            held_until: None,
            error: None,
            network: spec.policy.network,
            isolation: spec.isolation,
            only_outer_sandbox: false,
        };
        let record = JobRecord {
            info,
            spec,
            prompt_masked: None,
            worked: 0,
            next_policy: None,
            cut: false,
            delivering: None,
            held_clock: None,
        };
        self.journal.save(&record).await.map_err(|error| {
            RpcError::new(RpcError::INTERNAL, format!("cannot store the job: {error}"))
        })?;
        if let Some(client) = &record.info.client_id {
            self.clients.insert((record.info.cwd.clone(), client.clone()), id.clone());
        }
        let mut job = Job::new(record);
        job.record.info.last_seq = self.seq + 1;
        self.jobs.insert(id.clone(), job);
        if let (Some(child), Some(family)) = (&child, &self.family) {
            family.keep_child(&id, child);
        }
        self.save(&id).await;
        self.emit(&id, EventBody::State { state: JobState::Queued }).await;
        self.queue.push_back(id.clone());
        self.info(&id)
    }

    /// A follow-up from a job tool: only the user answers a waiting job.
    async fn job_send(&mut self, id: &str, text: String) -> Result<(), RpcError> {
        if self.jobs.get(id).is_some_and(|job| job.state() == JobState::Waiting) {
            return Err(wrong_state(format!(
                "job {id} waits for an answer from the user; only the user can answer it"
            )));
        }
        self.send(id, text, SendMode::Queue, None).await
    }

    async fn send(
        &mut self,
        id: &str,
        text: String,
        mode: SendMode,
        policy: Option<Policy>,
    ) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let state = job.state();
        let has_session = job.has_session();
        // A session that is still opening has not had its first text, so a new policy restarts it.
        let opening = job.live.as_ref().is_some_and(|live| !live.opened);
        let restart = opening && self.policy_changes(id, policy.as_ref());
        let same_policy =
            current_policy(&job.record.spec.policy, policy.clone()) == job.record.spec.policy;
        let idle_ready = has_session
            && same_policy
            && job.next_policy.is_none()
            && self.running() < self.job_limit()
            && !self.draining
            && !self.queue_paused();
        match state {
            JobState::Starting | JobState::Working | JobState::Waiting
                if has_session && !restart =>
            {
                self.send_busy(id, text, mode, policy).await
            }
            // The worktree is still being made, or the agent has not started yet. A policy that
            // differs reopens the job now, so that its session never opens under the old one.
            JobState::Starting | JobState::Working | JobState::Waiting => {
                if self.policy_changes(id, policy.as_ref()) {
                    self.continue_with(id, Some(&text), policy).await;
                    return Ok(());
                }
                self.hold_text(id, &text);
                self.save(id).await;
                Ok(())
            }
            JobState::Queued | JobState::Held => {
                let waits = self.waits_for_text(id);
                self.set_policy(id, policy);
                self.hold_text(id, &text);
                if waits {
                    // The text is sent again: the hold is over and the job runs with it.
                    if let Some(job) = self.jobs.get_mut(id) {
                        job.record.info.error = None;
                    }
                    self.enqueue(id).await;
                }
                self.save(id).await;
                Ok(())
            }
            JobState::Idle if idle_ready => self.send_idle(id, text, mode).await,
            JobState::Idle | JobState::Done => {
                self.can_continue(id)?;
                self.continue_with(id, Some(&text), policy).await;
                Ok(())
            }
            JobState::Failed | JobState::Stopped => {
                Err(wrong_state("the job has ended; call job.resume first"))
            }
        }
    }

    /// Adds text that the job's next session has to deliver.
    fn hold_text(&mut self, id: &str, text: &str) {
        if let Some(job) = self.jobs.get_mut(id) {
            job.hold_text(text);
        }
    }

    /// Whether a job without a running turn can get one.
    fn can_continue(&self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let info = &job.record.info;
        let limits = job.record.spec.limits;
        if let Some(owner) = info.native_session_id.as_deref().and_then(|s| self.claimed_by(s, id))
        {
            return Err(wrong_state(in_use(owner)));
        }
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

    async fn continue_with(&mut self, id: &str, text: Option<&str>, policy: Option<Policy>) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let base = job.next_policy.take().unwrap_or_else(|| job.record.spec.policy.clone());
        let wanted = current_policy(&base, policy);
        let changed = wanted != job.record.spec.policy;
        // A live session keeps the sandbox it was opened with, so it is closed for a new one.
        if changed && job.live.is_some() {
            self.drop_session(id).await;
        }
        let Some(job) = self.jobs.get_mut(id) else { return };
        job.record.spec.policy = wanted.clone();
        job.record.info.network = job.record.spec.policy.network;
        job.approved.clear();
        if let Some(text) = text {
            job.hold_text(text);
        }
        job.restarts.clear();
        job.fruitless = 0;
        job.record.info.error = None;
        if changed {
            self.pass_on(id, &wanted).await;
        }
        self.enqueue(id).await;
        self.save(id).await;
    }

    async fn resume(&mut self, id: &str, policy: Option<Policy>) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        match job.state() {
            JobState::Held => {
                if self.waits_for_text(id) {
                    return Err(wrong_state(TEXT_HELD));
                }
                self.held_until_passed(id)?;
                self.can_continue(id)?;
                self.set_policy(id, policy);
                self.enqueue(id).await;
            }
            JobState::Queued => self.set_policy(id, policy),
            JobState::Idle | JobState::Done | JobState::Failed | JobState::Stopped => {
                self.can_continue(id)?;
                // The user asks for the text again: a repeat that was held for the user is allowed.
                if let Some(job) = self.jobs.get_mut(id) {
                    job.record.delivering = None;
                }
                self.continue_with(id, None, policy).await;
            }
            JobState::Starting | JobState::Working | JobState::Waiting => {}
        }
        Ok(())
    }

    /// A held job goes on by itself when its quota has reset. Resuming it sooner would use a quota
    /// that has not been given back yet.
    fn held_until_passed(&self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let now = self.now();
        match job.record.info.held_until {
            Some(until) if until > now => Err(wrong_state(format!(
                "the job waits for its quota until {until} (milliseconds on the backend's clock) \
                 and goes on by itself then"
            ))),
            _ => Ok(()),
        }
    }

    /// Sets the policy a job without a running turn starts with. It replaces a policy that waits
    /// for the turn to end, and a missing one narrows the stored policy.
    fn set_policy(&mut self, id: &str, policy: Option<Policy>) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let base = job.next_policy.take().unwrap_or_else(|| job.record.spec.policy.clone());
        let wanted = current_policy(&base, policy);
        if wanted != job.record.spec.policy {
            job.approved.clear();
        }
        job.record.spec.policy = wanted;
        job.record.info.network = job.record.spec.policy.network;
    }

    /// A message or a resume keeps the access and network the job has, whatever the caller's current
    /// settings allow: they can only narrow them, unless the user said yes to more (`widen`).
    fn kept_level(&self, id: &str, sent: Option<Policy>, widen: bool) -> Option<Policy> {
        let mut sent = sent?;
        if let Some(job) = self.jobs.get(id).filter(|_| !widen) {
            let stored = job.next_policy.as_ref().unwrap_or(&job.record.spec.policy);
            sent.access = sent.access.min(stored.access);
            sent.network = sent.network.min(stored.network);
        }
        Some(sent)
    }

    /// Refuses a job whose terminal is being opened: a send or a resume would run its session too.
    fn refuse_claimed(&self, id: &str) -> Result<(), RpcError> {
        if lock_claims(&self.claims).contains(id) {
            let message = "a terminal is being opened for this job; wait until it is open";
            return Err(wrong_state(message));
        }
        Ok(())
    }

    async fn hand_over(&mut self, id: &str) -> Result<HandOver, RpcError> {
        self.refuse_claimed(id)?;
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
        let policy = match self.jobs.get(id) {
            Some(job) => match &job.next_policy {
                Some(waiting) => policy::narrow(&job.record.spec.policy, waiting),
                None => job.record.spec.policy.clone(),
            },
            None => Policy::default(),
        };
        // The claim is taken in this same step, so that no send or resume can come in between.
        lock_claims(&self.claims).insert(id.to_owned());
        let claim = TerminalClaim { claims: self.claims.clone(), job: id.to_owned() };
        Ok(HandOver { info, closing, policy, claim })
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
        // The clock went back: a hold keeps the time it had left, not the days it would take on
        // the clock as it is now.
        let back = self.last_tick.saturating_sub(now);
        self.last_tick = now;
        // After the computer slept, nobody has had a chance to say anything.
        let slept = passed >= limits::SLEEP_GAP;
        if back > 0 {
            let held: Vec<JobId> = self
                .jobs
                .iter_mut()
                .filter_map(|(id, job)| {
                    let until = job.record.info.held_until?;
                    job.record.info.held_until = Some(until.saturating_sub(back));
                    job.record.held_clock = Some(now);
                    Some(id.clone())
                })
                .collect();
            for id in held {
                self.save(&id).await;
            }
        }
        let ids: Vec<JobId> = self.jobs.keys().cloned().collect();
        for id in ids {
            self.tick_job(&id, now, passed, slept).await;
        }
        // A held job is saved at least this often, so that its saved clock is never far behind.
        let stale: Vec<JobId> = self
            .jobs
            .iter()
            .filter(|(_, job)| {
                job.record
                    .held_clock
                    .is_some_and(|saved| now.saturating_sub(saved) >= HOLD_CLOCK_EVERY)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.save(&id).await;
        }
        self.evict_finished(now);
        self.watch_quota(now).await;
        if !self.stopping {
            self.schedule().await;
        }
        self.retry_stores().await;
        // After the clock was set back, the last sweep lies in the future: it is due now.
        if now.checked_sub(self.last_sweep).is_none_or(|since| since >= limits::SWEEP_EVERY) {
            self.last_sweep = now;
            self.sweep().await;
        }
    }

    async fn tick_job(&mut self, id: &str, now: Millis, passed: Millis, slept: bool) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        match job.state() {
            // A hold without a time waits for the user's text, and nothing else starts it.
            JobState::Held if job.record.info.held_until.is_some_and(|until| until <= now) => {
                self.enqueue(id).await;
            }
            JobState::Working | JobState::Starting => {
                let working = job.state() == JobState::Working;
                let counted = working
                    && !slept
                    && limits::count(&mut job.worked, passed, {
                        &mut job.record.spec.limits.minutes
                    });
                let before = job.record.worked;
                job.record.worked = job.worked;
                let step_done = job.record.worked / WORKED_SAVE_STEP != before / WORKED_SAVE_STEP;
                if counted || step_done {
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
                        self.abort_turn(id).await;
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

    /// Takes finished jobs out of memory once they have been quiet for `limits::EVICT_AFTER`. The
    /// store keeps them; their last event number stays so that subscribers still see their events.
    fn evict_finished(&mut self, now: Millis) {
        for id in quiet_finished(&self.jobs, now) {
            if let Some(job) = self.jobs.remove(&id) {
                self.parked.insert(id, job.record.info.last_seq);
            }
        }
    }

    /// Brings back the jobs that a call names when they have left memory: their records come from
    /// the store, as they were saved.
    async fn load_for(&mut self, call: &Call) {
        match call {
            Call::Start(start, _) => {
                if let Some(id) = self.client_job(&start.0) {
                    self.load(&id).await;
                }
            }
            Call::ByClientId(folder, client, _) => {
                if let Some(id) = self.clients.get(&(folder.clone(), client.clone())).cloned() {
                    self.load(&id).await;
                }
            }
            Call::Get(jobs, _) => {
                for id in jobs {
                    self.load(id).await;
                }
            }
            Call::Send(id, ..)
            | Call::JobSend(id, ..)
            | Call::Answer(id, ..)
            | Call::Interrupt(id, ..)
            | Call::Stop(id, ..)
            | Call::Resume(id, ..)
            | Call::Rename(id, ..)
            | Call::HandOver(id, _)
            | Call::ToolsSecret(id, _) => self.load(id).await,
            _ => {}
        }
    }

    async fn load(&mut self, id: &str) {
        if self.jobs.contains_key(id) {
            return;
        }
        match self.journal.record(id).await {
            Ok(Some(record)) => {
                let mut job = Job::new(record);
                // As on a restart: a masked prompt is not kept, and nothing is sent again.
                let masked = job
                    .record
                    .prompt_masked
                    .unwrap_or_else(|| job.record.spec.prompt.contains(MASK_MARK));
                if masked {
                    job.record.spec.prompt.clear();
                    job.record.prompt_masked = Some(false);
                }
                self.jobs.insert(id.to_owned(), job);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(job = %id, %error, "cannot read a job back from the store")
            }
        }
        self.parked.remove(id);
    }

    async fn sweep(&mut self) {
        let now = self.now();
        let (mark, delete) = self.sweep_guard.look(now, self.parts.clock.running());
        // A mark that is not saved would let the next backend delete on one reading of the clock.
        if let Err(error) = self.journal.save_sweep_mark(mark).await {
            tracing::warn!(%error, "cannot save the time of the sweep: nothing is cleared out");
            return;
        }
        // A job whose newest record the store has not taken still reads as finished there, so the
        // store would judge it by the old record. Nothing is deleted until the record is saved.
        if !delete || self.jobs.values().any(|job| job.unsaved) {
            return;
        }
        match self.journal.sweep(now).await {
            Ok(removed) => {
                for id in removed {
                    self.parked.remove(&id);
                    if self.jobs.get(&id).is_some_and(|job| job.state().is_final()) {
                        self.jobs.remove(&id);
                    }
                    self.clients.retain(|_, job| *job != id);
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

/// The sessions the store kept. A damaged file is not fatal: the job records still say which
/// sessions there were, so they are read again from them.
fn saved_sessions(store: &dyn Store) -> Vec<SessionMemory> {
    match store.sessions() {
        Ok(sessions) => sessions,
        Err(error) => {
            tracing::warn!(%error, "cannot read the remembered sessions; taking them from the jobs");
            Vec::new()
        }
    }
}

/// How the job's session is resumed when the job opens. The first opening takes the way its
/// choice names. Any later opening goes to the session the job holds itself, so that session is
/// taken over and never forked: the claim already keeps other jobs out of it.
fn resume_mode(spec: &JobSpec, info: &JobInfo) -> ResumeAs {
    let first = info.native_session_id.is_none() || info.native_session_id == spec.resume;
    if !first || info.turns > 0 {
        return if info.native_session_id.is_some() { ResumeAs::TakeOver } else { ResumeAs::Plain };
    }
    match spec.session {
        SessionChoice::Fork(_) => ResumeAs::Fork,
        SessionChoice::Take(_) => ResumeAs::TakeOver,
        SessionChoice::Continue | SessionChoice::Fresh | SessionChoice::Pick(_) => ResumeAs::Plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The note that a turn was cut off is only sent for a turn that was cut off. A resumed idle
    /// job gets a plain go-on.
    #[test]
    fn the_cut_off_note_is_only_for_a_turn_that_was_cut_off() {
        assert_eq!(to_send("", true), CONTINUE);
        assert_eq!(to_send("", false), GO_ON);
        assert_eq!(to_send("\nnew text", false), "new text");
        assert_eq!(to_send("\nnew text", true), "new text");
    }
    fn job(id: &str, state: JobState, updated: Millis) -> Job {
        let info = JobInfo {
            id: id.into(),
            client_id: None,
            title: None,
            agent: AgentKind::Claude,
            model: None,
            state,
            cwd: PathBuf::from("/w"),
            worktree: None,
            parent: None,
            native_session_id: None,
            created: 0,
            updated,
            last_seq: 7,
            requests: Vec::new(),
            tokens: Tokens::default(),
            billing: Billing::Unknown,
            turns: 0,
            restarts: 0,
            held_until: None,
            error: None,
            network: Network::default(),
            isolation: Isolation::default(),
            only_outer_sandbox: false,
        };
        let spec = JobSpec {
            reserve_percent: None,
            client_id: None,
            agent: AgentChoice::default(),
            prompt: String::new(),
            cwd: PathBuf::from("/w"),
            worktree: false,
            model: None,
            effort: None,
            policy: Policy::default(),
            output_schema: None,
            limits: Limits::default(),
            parent: None,
            resume: None,
            session: SessionChoice::default(),
            title: None,
            job_tools: false,
            isolation: Isolation::default(),
        };
        Job::new(JobRecord {
            info,
            spec,
            prompt_masked: None,
            worked: 0,
            next_policy: None,
            cut: false,
            delivering: None,
            held_clock: None,
        })
    }

    /// A finished job that has been quiet for a while leaves memory: the store has it. A running
    /// job, or one that changed a moment ago, stays.
    #[test]
    fn a_finished_job_that_has_been_quiet_leaves_memory() {
        let now = 10 * limits::EVICT_AFTER;
        let mut jobs = HashMap::new();
        jobs.insert("quiet".to_owned(), job("quiet", JobState::Done, 0));
        jobs.insert("recent".to_owned(), job("recent", JobState::Done, now - 1));
        jobs.insert("running".to_owned(), job("running", JobState::Working, 0));
        assert_eq!(quiet_finished(&jobs, now), vec!["quiet".to_owned()]);
    }
}
