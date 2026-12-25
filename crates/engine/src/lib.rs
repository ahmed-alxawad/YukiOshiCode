//! Runs the jobs of the agent backend and answers the calls of its clients.

mod clock;
mod history;
mod journal;
mod limits;
mod params;
mod policy;
mod session;
mod subscribe;
mod table;
mod text;
mod worktree;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::watch;
use yukioshi_agent_protocol::*;
use yukioshi_agent_router::quota_left;

pub use clock::{Clock, SystemClock};

use table::{Call, Table};

/// How often the running engine looks at its deadlines.
const TICK: Duration = Duration::from_secs(1);
/// How long closing all sessions may take at the end.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
/// Planning takes probes this old and looks again behind the caller's back.
const PROBE_AGE: Millis = 60_000;
const PROBE_KEEP: Millis = 60 * 60_000;
/// How long planning waits for a usage number, since the caller of `job.start` waits too.
const PLAN_WAIT: Duration = Duration::from_secs(3);
const USAGE_AGE: Millis = 5 * 60_000;
/// How long a usage check may take in the background or for `usage.get`.
const USAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// What the engine is made of.
pub struct Parts {
    pub store: Arc<dyn Store>,
    pub adapters: Vec<Arc<dyn Adapter>>,
    pub planner: Arc<dyn Planner>,
    /// Answers `terminal.*`.
    pub terminals: Option<Arc<dyn Handler>>,
    /// Says which agent sessions a running terminal has open.
    pub in_terminal: Option<Arc<dyn InTerminal>>,
    pub clock: Arc<dyn Clock>,
    /// Where job worktrees are made. Must be outside every folder that sandboxes hide.
    pub worktrees: PathBuf,
    /// The git program, looked up in the user's PATH.
    pub git: Option<PathBuf>,
    pub known: Known,
}

/// Tells whether a running terminal has an agent session open. The engine does not use such a
/// session: two programs on one session would damage its history.
#[async_trait]
pub trait InTerminal: Send + Sync {
    async fn holds(&self, session: &str) -> Result<bool, RpcError>;
}

type UsageOutcome = Option<Result<UsageReport, String>>;
type UsageWatch = watch::Receiver<UsageOutcome>;

/// What was last heard about the agents.
#[derive(Default)]
pub struct Known {
    agents: Mutex<Option<(Millis, Vec<AgentInfo>)>>,
    usage: Mutex<HashMap<AgentKind, UsageReport>>,
    in_flight_usage: Mutex<HashMap<AgentKind, UsageWatch>>,
}

impl Parts {
    fn adapter(&self, kind: AgentKind) -> Option<Arc<dyn Adapter>> {
        self.adapters.iter().find(|adapter| adapter.kind() == kind).cloned()
    }

    /// The quota left of an agent for a model, from the last report it sent.
    fn left_of(
        &self,
        kind: AgentKind,
        model: Option<&str>,
        now: Millis,
    ) -> Option<(f32, Option<Millis>)> {
        let usage = self.known.usage.lock().ok()?;
        quota_left(usage.get(&kind), model, now)
    }

    fn remember_usage(&self, report: UsageReport) {
        if let Ok(mut usage) = self.known.usage.lock() {
            usage.insert(report.agent, report);
        }
    }
}

/// What is shown for an agent whose quota could not be read: no numbers, and the reason.
fn unread(kind: AgentKind, now: Millis, reason: String) -> UsageReport {
    UsageReport {
        agent: kind,
        windows: Vec::new(),
        fetched: now,
        source: "none".into(),
        note: Some(format!("not read: {reason}")),
    }
}

pub struct Engine {
    parts: Arc<Parts>,
    table: Table,
    /// Itself, for work that goes on after a call.
    this: Weak<Engine>,
}

impl Engine {
    /// Loads the jobs and resumes the unfinished ones.
    pub async fn open(parts: Parts) -> Result<Arc<Self>, StoreError> {
        let parts = Arc::new(parts);
        let table = Table::open(parts.clone()).await?;
        Ok(Arc::new_cyclic(|this| Self { parts, table, this: this.clone() }))
    }

    /// Looks at all deadlines once.
    pub async fn tick(&self) {
        // Fails only during shutdown, when nothing is due any more.
        let _ = self.table.ask(Call::Tick).await;
    }

    /// Ticks until the engine is dropped, and finds out about the agents so that the first
    /// planned job does not wait for that.
    pub fn keep_time(self: &Arc<Self>) {
        let first = self.clone();
        tokio::spawn(async move {
            first.agents(0).await;
            // A missing number is not an error: planning asks again.
            let _ = first.usage(None, true, USAGE_TIMEOUT).await;
        });
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(TICK);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let Some(engine) = engine.upgrade() else { return };
                engine.tick().await;
            }
        });
    }

    /// True while a job needs the backend to stay.
    pub fn busy(&self) -> watch::Receiver<bool> {
        self.table.busy.clone()
    }

    /// True once `server.finish` was called and no turn is running any more.
    pub fn drained(&self) -> watch::Receiver<bool> {
        self.table.drained.clone()
    }

    /// Ends all sessions and writes what is left. Jobs keep their state and resume next time.
    pub async fn shutdown(&self) {
        let closing = self.table.ask(Call::Shutdown).await.unwrap_or_default();
        let sessions = async {
            for session in closing {
                let _ = session.await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, sessions).await.is_err() {
            tracing::warn!("some agent sessions did not end in time");
        }
        // Their own time, so that shared processes end also when a session hangs.
        let adapters = async {
            for adapter in &self.parts.adapters {
                adapter.shutdown().await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, adapters).await.is_err() {
            tracing::warn!("some agents did not end in time");
        }
        self.table.journal().flush().await;
    }

    async fn agents(&self, max_age: Millis) -> Vec<AgentInfo> {
        let now = self.parts.clock.now();
        if let Ok(known) = self.parts.known.agents.lock()
            && let Some((at, agents)) = known.as_ref()
            && now.saturating_sub(*at) < max_age
        {
            return agents.clone();
        }
        let probes: Vec<_> = self
            .parts
            .adapters
            .iter()
            .map(|adapter| {
                let adapter = adapter.clone();
                tokio::spawn(async move { probe(&*adapter).await })
            })
            .collect();
        let mut agents = Vec::new();
        for probe in probes {
            agents.extend(probe.await.ok());
        }
        if let Ok(mut known) = self.parts.known.agents.lock() {
            *known = Some((now, agents.clone()));
        }
        agents
    }

    async fn usage(
        &self,
        only: Option<AgentKind>,
        fresh: bool,
        wait: Duration,
    ) -> Result<Vec<UsageReport>, RpcError> {
        let now = self.parts.clock.now();
        let recent = |report: &UsageReport| now.saturating_sub(report.fetched) < USAGE_AGE;
        // All at once: one agent that does not answer must not add to the others.
        let reads: Vec<_> = self
            .parts
            .adapters
            .iter()
            .filter(|adapter| only.is_none_or(|only| only == adapter.kind()))
            .map(|adapter| {
                let kind = adapter.kind();
                let cached = self.parts.known.usage.lock().ok().and_then(|u| u.get(&kind).cloned());
                let known = cached.clone().filter(|report| !fresh && recent(report));
                let read = match known {
                    Some(report) => tokio::spawn(async move { Ok(report) }),
                    None => {
                        let mut rx = self.start_or_join_usage(adapter);
                        tokio::spawn(async move {
                            match tokio::time::timeout(wait, rx.wait_for(Option::is_some)).await {
                                Ok(Ok(outcome)) => match outcome.as_ref() {
                                    Some(Ok(report)) => Ok(report.clone()),
                                    Some(Err(reason)) => Err(reason.clone()),
                                    None => Err("usage check ended without a result".to_string()),
                                },
                                Ok(Err(_)) => Err("usage check stopped".to_string()),
                                Err(_) => Err(AgentError::Timeout(wait).to_string()),
                            }
                        })
                    }
                };
                (kind, cached, read)
            })
            .collect();
        let mut reports = Vec::new();
        for (kind, cached, read) in reads {
            match read.await {
                Ok(Ok(report)) => reports.push(report),
                Ok(Err(reason)) if only.is_some() => {
                    return Err(RpcError::new(RpcError::INTERNAL, reason));
                }
                // An old number says more than none. Its age is in the report.
                Ok(Err(reason)) => {
                    reports.push(cached.unwrap_or_else(|| unread(kind, now, reason)));
                }
                Err(stopped) => {
                    reports.push(cached.unwrap_or_else(|| unread(kind, now, stopped.to_string())));
                }
            }
        }
        Ok(reports)
    }

    fn start_or_join_usage(&self, adapter: &Arc<dyn Adapter>) -> UsageWatch {
        let kind = adapter.kind();
        let mut in_flight = self
            .parts
            .known
            .in_flight_usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A check that crashed leaves a closed channel behind, and the next caller starts a new one.
        if let Some(rx) = in_flight.get(&kind).filter(|rx| rx.has_changed().is_ok()) {
            return rx.clone();
        }
        let (tx, rx) = watch::channel(None);
        in_flight.insert(kind, rx.clone());
        let parts = self.parts.clone();
        let adapter = adapter.clone();
        tokio::spawn(async move {
            let outcome = match tokio::time::timeout(USAGE_TIMEOUT, adapter.usage()).await {
                Ok(Ok(report)) => {
                    parts.remember_usage(report.clone());
                    Ok(report)
                }
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err(AgentError::Timeout(USAGE_TIMEOUT).to_string()),
            };
            parts
                .known
                .in_flight_usage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&kind);
            let _ = tx.send(Some(outcome));
        });
        rx
    }

    async fn plan(&self, request: &PlanRequest) -> Result<Plan, RpcError> {
        let now = self.parts.clock.now();
        let known = self.parts.known.agents.lock().ok().and_then(|known| known.clone());
        let agents = match known {
            Some((at, agents)) if now.saturating_sub(at) < PROBE_KEEP => {
                if now.saturating_sub(at) >= PROBE_AGE
                    && let Some(engine) = self.this.upgrade()
                {
                    tokio::spawn(async move { engine.agents(0).await });
                }
                agents
            }
            _ => self.agents(0).await,
        };
        let usage = self.usage(None, false, PLAN_WAIT).await?;
        self.parts
            .planner
            .plan(request, &agents, &usage, self.parts.clock.now())
            .map_err(|message| RpcError::new(RpcError::WRONG_STATE, message))
    }

    async fn start(&self, mut spec: JobSpec) -> Result<JobInfo, RpcError> {
        params::check_spec(&spec)?;
        if let Some(client) = spec.client_id.clone()
            && let Some(job) = self.table.ask(|reply| Call::ByClientId(client, reply)).await?
        {
            return Ok(job);
        }
        let agent = match params::named(spec.agent) {
            Some(agent) => agent,
            None => {
                let request = PlanRequest {
                    model: spec.model.clone(),
                    prompt: Some(spec.prompt.clone()),
                    output_schema: spec.output_schema.is_some(),
                    allow_all: spec.policy.access == yukioshi_agent_protocol::Access::Full,
                    ..PlanRequest::default()
                };
                let plan = self.plan(&request).await?;
                spec.model = spec.model.or(plan.model);
                spec.effort = spec.effort.or(plan.effort);
                plan.agent
            }
        };
        if self.parts.adapter(agent).is_none() {
            let message = format!("{agent:?} is not installed");
            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
        }
        self.table.ask(|reply| Call::Start(Box::new((spec, agent)), reply)).await?
    }

    /// `terminal.open` with a job opens that job's session: the engine says where and what.
    async fn open_job_terminal(&self, mut params: Value) -> Result<Value, RpcError> {
        let Some(fields) = params.as_object_mut() else { return Ok(params) };
        if fields.contains_key("resume") {
            let message = "give the job, not a session";
            return Err(RpcError::new(RpcError::INVALID_PARAMS, message));
        }
        let Some(job) = fields.remove("job") else { return Ok(params) };
        let job: String = params::read(job)?;
        self.refuse_in_terminal(&job).await?;
        let taken = self.table.ask(|reply| Call::HandOver(job, reply)).await??;
        if let Some(closing) = taken.closing {
            let _ = closing.await;
        }
        let info = taken.info;
        let folder = match (&info.worktree, &self.parts.git) {
            (Some(tree), Some(git)) => worktree::prepare(git, &info.cwd, tree)
                .await
                .map_err(|reason| RpcError::new(RpcError::WRONG_STATE, reason))?,
            _ => info.cwd,
        };
        fields.insert("agent".into(), params::value(info.agent)?);
        fields.insert("cwd".into(), params::value(folder)?);
        fields.insert("resume".into(), params::value(info.native_session_id)?);
        Ok(params)
    }

    /// Refuses a job whose agent session a terminal has open: two programs on one session would
    /// damage its history.
    async fn refuse_in_terminal(&self, job: &str) -> Result<(), RpcError> {
        let Some(terminals) = &self.parts.in_terminal else { return Ok(()) };
        let info = self.job(job.to_string()).await?;
        let Some(session) = info.native_session_id else { return Ok(()) };
        if terminals.holds(&session).await? {
            let message = "this job is open in a terminal; end the agent there first";
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        }
        Ok(())
    }

    async fn jobs(&self, ids: Vec<JobId>) -> Result<Vec<JobInfo>, RpcError> {
        self.table.ask(|reply| Call::Get(ids, reply)).await?
    }

    async fn job(&self, id: String) -> Result<JobInfo, RpcError> {
        let jobs = self.jobs(vec![id]).await?;
        jobs.into_iter()
            .next()
            .ok_or_else(|| RpcError::new(RpcError::NOT_FOUND, "there is no such job"))
    }

    /// Returns when one of the jobs needs an answer, is idle or has ended, or when the time is up.
    async fn wait(
        &self,
        ids: Vec<JobId>,
        limit: Option<u64>,
        states: Vec<JobState>,
    ) -> Result<Vec<JobInfo>, RpcError> {
        // Subscribed before the first look, so that no change slips in between.
        let mut changed = self.table.changed.clone();
        let settled = async {
            loop {
                changed.borrow_and_update();
                let jobs = self.jobs(ids.clone()).await?;
                // A job that has ended is returned too, so that a named state it never reaches
                // does not hold the call up.
                let settled = |job: &JobInfo| {
                    job.state.is_final()
                        || if states.is_empty() {
                            matches!(job.state, JobState::Waiting | JobState::Idle)
                        } else {
                            states.contains(&job.state)
                        }
                };
                if jobs.iter().any(settled) {
                    return Ok(jobs);
                }
                if changed.changed().await.is_err() {
                    return Ok(jobs);
                }
            }
        };
        match limit {
            None => settled.await,
            Some(seconds) => {
                match tokio::time::timeout(Duration::from_secs(seconds), settled).await {
                    Ok(jobs) => jobs,
                    Err(_) => self.jobs(ids).await,
                }
            }
        }
    }

    async fn result(&self, id: String) -> Result<JobResult, RpcError> {
        let info = self.job(id).await?;
        let history = history::History::read(self.table.journal(), &info.id)
            .await
            .map_err(|error| RpcError::new(RpcError::INTERNAL, error.to_string()))?;
        Ok(history.result(&info))
    }
}

async fn probe(adapter: &dyn Adapter) -> AgentInfo {
    let probed = tokio::time::timeout(limits::PROBE_TIMEOUT, adapter.probe()).await;
    probed.unwrap_or(Err(AgentError::Timeout(limits::PROBE_TIMEOUT))).unwrap_or_else(|error| {
        AgentInfo {
            kind: adapter.kind(),
            program: None,
            version: None,
            models: Vec::new(),
            abilities: Abilities::default(),
            problem: Some(error.to_string()),
        }
    })
}

/// Calls that start work or decide for the user. A process of an agent may only look.
const FOR_THE_USER: [&str; 10] = [
    "job.start",
    "job.send",
    "job.answer",
    "job.interrupt",
    "job.stop",
    "job.resume",
    "terminal.open",
    "terminal.attach",
    "terminal.input",
    "server.finish",
];

#[async_trait]
impl Handler for Engine {
    async fn call(&self, peer: &Peer, method: &str, params: Value) -> Result<Reply, RpcError> {
        if peer.is_agent_child
            && (FOR_THE_USER.contains(&method)
                || matches!(method, "terminal.resize" | "terminal.close"))
        {
            let message = format!("an agent may not call {method}");
            return Err(RpcError::new(RpcError::NOT_ALLOWED, message));
        }
        if method.starts_with("terminal.") {
            let params = match method {
                "terminal.open" => self.open_job_terminal(params).await?,
                _ => params,
            };
            return match &self.parts.terminals {
                Some(terminals) => terminals.call(peer, method, params).await,
                None => Err(params::unknown(method)),
            };
        }
        let value = match method {
            "agents.list" => params::value(self.agents(0).await)?,
            "job.start" => params::value(self.start(params::read(params)?).await?)?,
            "job.send" => {
                let p: params::Send = params::read(params)?;
                params::check_text(&p.text)?;
                self.refuse_in_terminal(&p.job).await?;
                let id = p.job.clone();
                let call = |reply| Call::Send(p.job, p.text, p.mode, reply);
                let sent = self.table.ask(call).await??;
                match p.wait {
                    None => params::value(sent)?,
                    Some(seconds) => {
                        let waited = self.wait(vec![id], Some(seconds), Vec::new()).await?;
                        params::value(waited.into_iter().next().unwrap_or(sent))?
                    }
                }
            }
            "job.answer" => {
                let p: params::Reply = params::read(params)?;
                let call = |reply| Call::Answer(p.job, p.request, p.answer, reply);
                params::value(self.table.ask(call).await??)?
            }
            "job.interrupt" | "job.stop" => {
                let p: params::Job = params::read(params)?;
                let call = |reply| match method {
                    "job.interrupt" => Call::Interrupt(p.job, reply),
                    _ => Call::Stop(p.job, reply),
                };
                params::value(self.table.ask(call).await??)?
            }
            "job.resume" => {
                let p: params::Job = params::read(params)?;
                self.refuse_in_terminal(&p.job).await?;
                params::value(self.table.ask(|reply| Call::Resume(p.job, reply)).await??)?
            }
            "job.get" => params::value(self.job(params::read::<params::Job>(params)?.job).await?)?,
            "job.list" => {
                let p: params::List = params::read(params)?;
                params::value(self.table.ask(|reply| Call::List(p.all, reply)).await?)?
            }
            "job.result" => {
                params::value(self.result(params::read::<params::Job>(params)?.job).await?)?
            }
            "job.wait" => {
                let p: params::Wait = params::read(params)?;
                params::value(self.wait(p.jobs, p.seconds, p.states).await?)?
            }
            "usage.get" => {
                let p: params::Usage = params::read(params)?;
                params::value(self.usage(params::named(p.agent), p.fresh, USAGE_TIMEOUT).await?)?
            }
            "plan.preview" => params::value(self.plan(&params::read(params)?).await?)?,
            "events.subscribe" => {
                let p: params::Subscribe = params::read(params)?;
                let jobs = p.jobs.map(|jobs| jobs.into_iter().collect());
                let stream = subscribe::start(self.table.clone(), p.after, jobs).await?;
                let (seq, _) = self.table.heads().await?;
                return Ok(Reply::Stream(serde_json::json!({ "seq": seq }), stream));
            }
            "server.finish" => {
                self.table.ask(Call::Finish).await?;
                Value::Null
            }
            _ => return Err(params::unknown(method)),
        };
        Ok(Reply::Value(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_timeout_is_thirty_seconds_while_plan_wait_stays_three() {
        assert_eq!(USAGE_TIMEOUT, Duration::from_secs(30));
        assert_eq!(PLAN_WAIT, Duration::from_secs(3));
    }
}
