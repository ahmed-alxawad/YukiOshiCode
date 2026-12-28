//! `usage.watch`: the open windows that get the usage of the agents as it changes.
//!
//! One poller serves every watcher. It reads an agent through the same `Engine::usage` path as
//! `usage.get` (the adapter's free request, shared with the in-flight check), at most one reading per
//! agent at a time. Intervals are measured on the running clock, which nobody can set, so a clock
//! that jumps causes neither a burst nor a silence; the wall clock only decides when a reset time has
//! passed, and each reset time triggers at most one reading.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use yukioshi_agent_protocol::{
    AgentKind, JobCost, JobId, Millis, Peer, Reply, RpcError, UsageReport, UsageWindow,
};

use crate::{Engine, Parts, USAGE_TIMEOUT, params};

/// Between two readings of an agent while no job runs.
const INTERVAL_IDLE: Millis = 10 * 60_000;
/// Between two readings of an agent while a job runs.
const INTERVAL_BUSY: Millis = 60_000;
/// The longest wait after failed readings.
const BACKOFF_MAX: Millis = 30 * 60_000;
/// The shortest gap between two readings that a passed reset time causes.
const RESET_GAP: Millis = 60_000;
/// How often the poller looks at the due readings.
const TICK: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Agent {
    /// The last report that was read; old windows stay while reads fail.
    report: Option<UsageReport>,
    /// The reason the last reading failed, `None` after a good one.
    error: Option<String>,
    failures: u32,
    /// Running-clock time of the next reading.
    due: Millis,
    /// Running-clock time of the last reading that finished.
    last_read: Option<Millis>,
    reading: bool,
    /// Reset times already handled, so that each one causes one reading.
    resets: HashSet<Millis>,
}

/// The time from the first job of an agent that runs until the reading after its last job ends.
/// A window's use is measured only over a span that held one job and had a reading at both ends.
#[derive(Default)]
struct Span {
    /// Every job of the agent that ran in the span.
    jobs: HashSet<JobId>,
    /// The windows of the last reading before the span began; `None` when no reading was there.
    before: Option<Vec<UsageWindow>>,
    /// Set when the last job has ended: the span waits for the reading after it.
    ended: bool,
}

#[derive(Default)]
struct State {
    agents: BTreeMap<AgentKind, Agent>,
    /// The agents that have a job running now: their readings come at the busy interval.
    running: HashSet<AgentKind>,
    /// Notices already sent: agent, window, model, reset time and level.
    notified: HashSet<String>,
    /// The windows that are at a low level, for the "back" notice: agent, window and model. Kept
    /// across a restart, so that a window that is fine again after it still gets its "back" notice.
    low: HashSet<String>,
    /// Whether the poller task runs.
    poller: bool,
    /// The last snapshot sent to the watchers, so that only a change is sent.
    last_sent: Option<Value>,
    /// What the finished jobs cost, per agent and model.
    costs: BTreeMap<(AgentKind, Option<String>), JobCost>,
    /// The spans of the running jobs, per agent.
    spans: BTreeMap<AgentKind, Span>,
    /// The measured percent of a finished job, waiting for the job's end (its model).
    measured: BTreeMap<JobId, (String, f64)>,
    /// The finished jobs whose measure is still to come: agent and model.
    model_of: BTreeMap<JobId, (AgentKind, Option<String>)>,
}

/// Shared by all `usage.watch` clients.
pub(crate) struct UsageWatch {
    changes: broadcast::Sender<Value>,
    watchers: AtomicUsize,
    state: Mutex<State>,
}

/// Counts one open window; a closed connection gives it up.
struct Window(Arc<UsageWatch>);

impl Drop for Window {
    fn drop(&mut self) {
        self.0.watchers.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Default for UsageWatch {
    fn default() -> Self {
        Self {
            changes: broadcast::channel(64).0,
            watchers: AtomicUsize::new(0),
            state: Mutex::default(),
        }
    }
}

impl UsageWatch {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The notices that the last run already sent, and the windows that were low, read back from the
    /// store at start. A low window is kept as `low|<window>`; a file without those has none.
    pub(crate) fn restore(&self, keys: Vec<String>) {
        let mut state = self.lock();
        for key in keys {
            match key.strip_prefix(LOW_PREFIX) {
                Some(window) => {
                    state.low.insert(window.to_string());
                }
                None => {
                    state.notified.insert(key);
                }
            }
        }
    }

    /// The job costs kept by the last run, read back from the store at start.
    pub(crate) fn restore_costs(&self, costs: Vec<JobCost>) {
        let mut state = self.lock();
        for mut cost in costs {
            // A record from before the count was kept: its average counts as one measured job.
            if cost.percent_avg.is_some() && cost.percent_jobs == 0 {
                cost.percent_jobs = 1;
            }
            let key = (cost.agent, cost.model.clone());
            state.costs.insert(key, cost);
        }
    }

    /// A job reached its end: its tokens count in the average of its agent and model. Only the
    /// tokens are known here; the percent of a window is not measured, so it stays `None`.
    pub(crate) fn job_done(
        &self,
        parts: &Parts,
        job: &str,
        agent: AgentKind,
        model: Option<String>,
        tokens: u64,
    ) {
        let mut state = self.lock();
        let cost = state.costs.entry((agent, model.clone())).or_insert_with(|| JobCost {
            agent,
            model: model.clone(),
            jobs: 0,
            tokens_avg: 0,
            percent_avg: None,
            window: None,
            percent_jobs: 0,
        });
        let total = u128::from(cost.tokens_avg) * u128::from(cost.jobs) + u128::from(tokens);
        cost.jobs = cost.jobs.saturating_add(1);
        cost.tokens_avg = u64::try_from(total / u128::from(cost.jobs)).unwrap_or(u64::MAX);
        // The percent comes when the span of the job has its reading after it, before or after this.
        if let Some(measure) = state.measured.remove(job) {
            state.apply(agent, model, measure);
        } else if state.spans.get(&agent).is_some_and(|span| span.jobs.contains(job)) {
            state.model_of.insert(job.to_owned(), (agent, model));
        }
        let list: Vec<JobCost> = state.costs.values().cloned().collect();
        if let Err(error) = parts.store.save_usage_costs(&list) {
            tracing::warn!(%error, "cannot keep the job costs; a restart loses them");
        }
        self.send_if_changed(&mut state);
    }

    /// Tells which jobs run now, and for which agent. Called when the job states change: an agent's
    /// span begins with its first job and ends with its last one, and then waits for the next reading.
    pub(crate) fn set_running(&self, active: Vec<(JobId, AgentKind)>) {
        let mut state = self.lock();
        let mut per: BTreeMap<AgentKind, HashSet<JobId>> = BTreeMap::new();
        for (job, agent) in active {
            per.entry(agent).or_default().insert(job);
        }
        state.running = per.keys().copied().collect();
        let kinds: BTreeSet<AgentKind> =
            per.keys().copied().chain(state.spans.keys().copied()).collect();
        for kind in kinds {
            let now_jobs = per.remove(&kind).unwrap_or_default();
            if !now_jobs.is_empty() {
                if state.spans.get(&kind).is_some_and(|span| span.ended) {
                    // A job began before the reading after the last one: that reading would count
                    // its use too, so the span before it is not measured.
                    state.resolve(kind, None);
                    state.spans.insert(kind, Span { jobs: now_jobs, before: None, ended: false });
                    continue;
                }
                match state.spans.get_mut(&kind) {
                    Some(span) => span.jobs.extend(now_jobs),
                    None => {
                        let before = state
                            .agents
                            .get(&kind)
                            .and_then(|agent| agent.report.as_ref())
                            .map(|report| report.windows.clone());
                        state.spans.insert(kind, Span { jobs: now_jobs, before, ended: false });
                    }
                }
            } else if let Some(span) = state.spans.get_mut(&kind)
                && !span.ended
            {
                span.ended = true;
                // The reading after the last job comes at once.
                state.agents.entry(kind).or_default().due = 0;
            }
        }
    }

    /// A reading that the program caused (a `rate_limit_event`, `account/rateLimits/updated`) is
    /// stored at once, as if the poller had read it. A report without windows is not a value.
    pub(crate) fn event(&self, parts: &Parts, report: UsageReport) {
        if report.windows.is_empty() {
            return;
        }
        let now = parts.clock.running();
        let mut state = self.lock();
        let kind = report.agent;
        self.record(parts, &mut state, kind, report, now);
        self.send_if_changed(&mut state);
    }

    /// Asks for a reading of an agent at once, for example after a limit message.
    pub(crate) fn request_read(&self, kind: AgentKind, now: Millis) {
        let mut state = self.lock();
        let agent = state.agents.entry(kind).or_default();
        agent.due = agent.due.min(now);
    }

    /// Stores a good reading: the notices it causes, the next reading time of the agent.
    fn record(
        &self,
        parts: &Parts,
        state: &mut State,
        kind: AgentKind,
        report: UsageReport,
        now: Millis,
    ) {
        // The reading after the last job of a span measures the span.
        if state.spans.get(&kind).is_some_and(|span| span.ended) {
            let windows = report.windows.clone();
            let applied = state.resolve(kind, Some(windows));
            if applied {
                save_costs(parts, state);
            }
        }
        // An agent with a job running is read at the busy interval, any other at the idle one.
        let busy = state.running.contains(&kind);
        let interval = if busy { INTERVAL_BUSY } else { INTERVAL_IDLE };
        let agent = state.agents.entry(kind).or_default();
        // Without a watcher nobody would hear a notice, so it is not counted as sent: the next watcher
        // gets it.
        let watched = self.watchers.load(Ordering::SeqCst) > 0;
        let found = if watched {
            notices(kind, &report, &mut state.low, &mut state.notified)
        } else {
            Vec::new()
        };
        agent.report = Some(report);
        agent.error = None;
        agent.failures = 0;
        agent.reading = false;
        agent.last_read = Some(now);
        agent.due = now.saturating_add(interval);
        // A low window is kept even when no notice is new: a restart must still know it was low.
        if watched {
            save_notices(parts, &state.notified, &state.low);
        }
        for notice in found {
            let _ = self.changes.send(notice);
        }
    }

    /// The reports as the wire shows them: every window, the time of the value, and the error of
    /// the last reading. An agent never read is listed with no windows and the reason.
    fn snapshot(state: &State) -> Value {
        let reports: Vec<Value> = state
            .agents
            .iter()
            .map(|(kind, agent)| {
                let windows = agent.report.as_ref().map(|report| {
                    report
                        .windows
                        .iter()
                        .map(|w| {
                            json!({
                                "name": w.name,
                                "percent_left": w.percent_left,
                                "resets_at": w.resets_at,
                                "minutes": w.minutes,
                                "model": w.model,
                            })
                        })
                        .collect::<Vec<_>>()
                });
                json!({
                    "agent": kind,
                    "windows": windows.unwrap_or_default(),
                    "fetched": agent.report.as_ref().map(|report| report.fetched),
                    "source": agent.report.as_ref().map(|report| report.source.clone()),
                    "error": agent.error,
                })
            })
            .collect();
        let costs: Vec<&JobCost> = state.costs.values().collect();
        json!({ "reports": reports, "costs": costs })
    }

    /// Sends the snapshot to the watchers when it differs from the last one sent.
    fn send_if_changed(&self, state: &mut State) {
        let snapshot = Self::snapshot(state);
        if state.last_sent.as_ref() == Some(&snapshot) {
            return;
        }
        let mut change = snapshot.clone();
        change["$notify"] = json!("usage.changed");
        state.last_sent = Some(snapshot);
        // Nobody watching is no failure.
        let _ = self.changes.send(change);
    }
}

impl State {
    /// Whether a job runs for an agent, or its span waits for the reading after its last job.
    fn reads_without_window(&self, kind: AgentKind) -> bool {
        self.running.contains(&kind) || self.spans.get(&kind).is_some_and(|span| span.ended)
    }

    /// Whether any reading without a window is wanted: a job runs, or a span waits for its reading.
    fn any_reason(&self) -> bool {
        !self.running.is_empty() || self.spans.values().any(|span| span.ended)
    }

    /// Ends the span of an agent with the reading after its last job, if it has one. The span is
    /// measured only when it held one job and both readings have the window. Returns whether a
    /// percent was applied.
    fn resolve(&mut self, kind: AgentKind, after: Option<Vec<UsageWindow>>) -> bool {
        let Some(span) = self.spans.remove(&kind) else { return false };
        let measure = match (span.jobs.len(), span.before.as_deref(), after.as_deref()) {
            (1, Some(before), Some(after)) => measure(before, after),
            _ => None,
        };
        let Some(measure) = measure else {
            for job in &span.jobs {
                self.model_of.remove(job);
            }
            return false;
        };
        let Some(job) = span.jobs.into_iter().next() else { return false };
        match self.model_of.remove(&job) {
            Some((agent, model)) => {
                self.apply(agent, model, measure);
                true
            }
            None => {
                self.measured.insert(job, measure);
                false
            }
        }
    }

    /// Adds one measured job to the average percent of its agent and model. An average of another
    /// window is not mixed in: it starts again.
    fn apply(&mut self, agent: AgentKind, model: Option<String>, (window, used): (String, f64)) {
        let key = (agent, model.clone());
        let cost = self.costs.entry(key.clone()).or_insert_with(|| JobCost {
            agent,
            model,
            jobs: 0,
            tokens_avg: 0,
            percent_avg: None,
            window: None,
            percent_jobs: 0,
        });
        if cost.window.as_deref() != Some(window.as_str()) {
            cost.percent_jobs = 0;
        }
        let total = cost.percent_avg.unwrap_or(0.0) * f64::from(cost.percent_jobs) + used;
        cost.percent_jobs = cost.percent_jobs.saturating_add(1);
        cost.percent_avg = Some(total / f64::from(cost.percent_jobs));
        cost.window = Some(window);
    }
}

/// The percent that one job used of the window with the least left before it, from two readings
/// that have the same window and reset time. A window that went down the other way is not measured.
fn measure(before: &[UsageWindow], after: &[UsageWindow]) -> Option<(String, f64)> {
    before
        .iter()
        .filter_map(|b| {
            let a = after
                .iter()
                .find(|a| a.name == b.name && a.model == b.model && a.resets_at == b.resets_at)?;
            let used = f64::from(b.percent_left) - f64::from(a.percent_left);
            (used >= 0.0).then(|| (f64::from(b.percent_left), b.name.clone(), used))
        })
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, name, used)| (name, used))
}

/// Keeps the job costs, so that a restart keeps them.
fn save_costs(parts: &Parts, state: &State) {
    let list: Vec<JobCost> = state.costs.values().cloned().collect();
    if let Err(error) = parts.store.save_usage_costs(&list) {
        tracing::warn!(%error, "cannot keep the job costs; a restart loses them");
    }
}

/// The level of a window, from the percent left. `None` means the window is fine.
fn level(percent_left: f32) -> Option<&'static str> {
    if percent_left <= 0.0 {
        Some("empty")
    } else if percent_left <= 5.0 {
        Some("5")
    } else if percent_left <= 20.0 {
        Some("20")
    } else {
        None
    }
}

/// The notices a report causes: one per agent, window, reset period and level. A window that is
/// fine again after a low level gets one "back" notice for its reset period.
fn notices(
    kind: AgentKind,
    report: &UsageReport,
    low: &mut HashSet<String>,
    notified: &mut HashSet<String>,
) -> Vec<Value> {
    let mut out = Vec::new();
    for window in &report.windows {
        let base = format!("{kind:?}|{}|{}", window.name, window.model.as_deref().unwrap_or(""));
        let reset = window.resets_at.unwrap_or(0);
        let (now, percent) = match level(window.percent_left) {
            Some(now) => {
                low.insert(base.clone());
                (now, window.percent_left)
            }
            None if low.remove(&base) => ("back", window.percent_left),
            None => continue,
        };
        if notified.insert(format!("{base}|{reset}|{now}")) {
            out.push(json!({
                "$notify": "usage.notice",
                "agent": kind,
                "window": window.name,
                "model": window.model,
                "level": now,
                "percent_left": percent,
                "resets_at": window.resets_at,
            }));
        }
    }
    out
}

impl Engine {
    /// How many `usage.watch` windows are open now.
    pub fn usage_watchers(&self) -> usize {
        self.usage_watch.watchers.load(Ordering::SeqCst)
    }

    /// Answers `usage.watch {on}`. With `on`, the connection is a watcher until it closes: it gets the
    /// current reports, then `usage.changed` and `usage.notice` events.
    pub(crate) async fn watch_usage(&self, peer: &Peer, params: Value) -> Result<Reply, RpcError> {
        if peer.is_agent_child {
            let text = "an agent may not watch the usage";
            return Err(RpcError::new(RpcError::NOT_ALLOWED, text));
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct On {
            on: bool,
        }
        let p: On = params::read(params)?;
        if !p.on {
            // Nobody watches any more: the last state, and no reading.
            return Ok(Reply::Value(UsageWatch::snapshot(&self.usage_watch.lock())));
        }
        let watch = self.usage_watch.clone();
        let window = Window(watch.clone());
        watch.watchers.fetch_add(1, Ordering::SeqCst);
        // Subscribed before the reading, so that a notice the reading causes reaches this window.
        let mut changes = watch.changes.subscribe();
        let first = self.usage_snapshot().await;
        let (out, incoming) = mpsc::channel(64);
        tokio::spawn(async move {
            // The window counts while this task runs: it ends when the client is gone.
            let _window = window;
            loop {
                tokio::select! {
                    () = out.closed() => break,
                    change = changes.recv() => match change {
                        Ok(change) => {
                            if out.send(change).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let mut snapshot = UsageWatch::snapshot(&watch.lock());
                            snapshot["$notify"] = json!("usage.changed");
                            if out.send(snapshot).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                }
            }
        });
        self.start_usage_poller();
        Ok(Reply::Stream(first, incoming))
    }

    /// The reports now: a fresh reading where the cache is old, and the last state otherwise.
    async fn usage_snapshot(&self) -> Value {
        if let Ok(reports) = self.usage(None, false, USAGE_TIMEOUT).await {
            self.absorb(reports);
        }
        UsageWatch::snapshot(&self.usage_watch.lock())
    }

    /// Stores what was read. An unread agent keeps its old report and gets the reason.
    pub(crate) fn absorb(&self, reports: Vec<UsageReport>) {
        let now = self.parts.clock.running();
        let mut state = self.usage_watch.lock();
        for report in reports {
            let kind = report.agent;
            let unread = report.windows.is_empty()
                && report.note.as_deref().is_some_and(|note| note.starts_with("not read: "));
            if unread {
                let reason = report.note.clone().unwrap_or_default();
                self.record_failure(&mut state, kind, reason, now);
            } else {
                self.usage_watch.record(&self.parts, &mut state, kind, report, now);
            }
        }
        self.usage_watch.send_if_changed(&mut state);
    }

    /// A reading that failed for the poller: the back-off starts, and the watchers hear of it.
    fn fail_reading(&self, kind: AgentKind, reason: String) {
        let now = self.parts.clock.running();
        let mut state = self.usage_watch.lock();
        self.record_failure(&mut state, kind, reason, now);
        self.usage_watch.send_if_changed(&mut state);
    }

    fn record_failure(&self, state: &mut State, kind: AgentKind, reason: String, now: Millis) {
        // The one reading after a span is not repeated: a span without it stays unmeasured.
        if state.spans.get(&kind).is_some_and(|span| span.ended) {
            state.resolve(kind, None);
        }
        let agent = state.agents.entry(kind).or_default();
        agent.failures = agent.failures.saturating_add(1);
        agent.error = Some(reason);
        agent.reading = false;
        agent.last_read = Some(now);
        agent.due = now.saturating_add(backoff(agent.failures));
    }

    /// Starts the poller when a reason to read exists: an open window, or a job that runs for an agent.
    pub(crate) fn start_usage_poller(&self) {
        let Some(engine) = self.this.upgrade() else { return };
        {
            let mut state = self.usage_watch.lock();
            let reason = self.usage_watch.watchers.load(Ordering::SeqCst) > 0 || state.any_reason();
            if state.poller || !reason {
                return;
            }
            state.poller = true;
        }
        let weak = Arc::downgrade(&engine);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(TICK).await;
                let Some(engine) = weak.upgrade() else { return };
                if !engine.poll_usage().await {
                    return;
                }
            }
        });
    }

    /// One pass of the poller. Returns false when no window is open any more.
    async fn poll_usage(self: &Arc<Self>) -> bool {
        let watch = self.usage_watch.clone();
        let now = self.parts.clock.running();
        let wall = self.parts.clock.now();
        let mut due = Vec::new();
        {
            let mut state = watch.lock();
            // Without an open window, only an agent with a job running is read; with no job either,
            // the poller stops. The check and the stop share the lock that the start uses.
            let watched = watch.watchers.load(Ordering::SeqCst) > 0;
            if !watched && !state.any_reason() {
                state.poller = false;
                return false;
            }
            for adapter in &self.parts.adapters {
                let kind = adapter.kind();
                if !watched && !state.reads_without_window(kind) {
                    continue;
                }
                let interval =
                    if state.running.contains(&kind) { INTERVAL_BUSY } else { INTERVAL_IDLE };
                let agent = state.agents.entry(kind).or_default();
                // A reset time that has passed causes one reading, not one per clock tick.
                let passed: Vec<Millis> = agent
                    .report
                    .iter()
                    .flat_map(|report| report.windows.iter())
                    .filter_map(|window| window.resets_at)
                    .filter(|reset| *reset <= wall && *reset > 0)
                    .collect();
                for reset in passed {
                    let gap_ok =
                        agent.last_read.is_none_or(|at| now.saturating_sub(at) >= RESET_GAP);
                    if agent.resets.insert(reset) && gap_ok {
                        agent.due = agent.due.min(now);
                    }
                }
                if !agent.reading && now >= agent.due {
                    agent.reading = true;
                    due.push(kind);
                } else if agent.due > now.saturating_add(interval) {
                    // A clock that went back cannot push a reading later than one interval away.
                    agent.due = now.saturating_add(interval);
                }
            }
        }
        for kind in due {
            let engine = self.clone();
            tokio::spawn(async move {
                match engine.usage(Some(kind), true, USAGE_TIMEOUT).await {
                    Ok(reports) => {
                        let mine: Vec<UsageReport> =
                            reports.into_iter().filter(|report| report.agent == kind).collect();
                        if mine.is_empty() {
                            engine.fail_reading(kind, "no report from the agent".into());
                        } else {
                            engine.absorb(mine);
                        }
                    }
                    Err(error) => engine.fail_reading(kind, error.message),
                }
            });
        }
        true
    }
}

/// The wait after `failures` failed readings in a row: 1, 2, 4 ... minutes, at most 30.
fn backoff(failures: u32) -> Millis {
    let minutes = 1u64.checked_shl(failures.saturating_sub(1).min(20)).unwrap_or(u64::MAX);
    minutes.saturating_mul(60_000).min(BACKOFF_MAX)
}

/// The prefix of a stored key that marks a window as low (see `restore`).
const LOW_PREFIX: &str = "low|";

/// Keeps the notices sent and the low windows, so that a restart does not send the notices again and
/// still sends the "back" notice of a window that was low.
fn save_notices(parts: &Parts, notified: &HashSet<String>, low: &HashSet<String>) {
    let mut keys: Vec<String> = notified.iter().cloned().collect();
    keys.extend(low.iter().map(|window| format!("{LOW_PREFIX}{window}")));
    keys.sort();
    if let Err(error) = parts.store.save_usage_notices(&keys) {
        tracing::warn!(%error, "cannot keep the usage notices; a restart may send them again");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_off_doubles_from_one_minute_to_thirty() {
        let minutes: Vec<u64> = (1..=7).map(|n| backoff(n) / 60_000).collect();
        assert_eq!(minutes, vec![1, 2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn levels_follow_the_percent_left() {
        assert_eq!(level(50.0), None);
        assert_eq!(level(20.0), Some("20"));
        assert_eq!(level(5.0), Some("5"));
        assert_eq!(level(0.0), Some("empty"));
    }
}
