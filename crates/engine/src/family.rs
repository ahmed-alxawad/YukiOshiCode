//! The job family: the child jobs that a job starts through the job tools, and the endpoint each
//! job's agent reaches them by. The table calls this at a job's start and end. Who may start what,
//! and for how long, is decided by `yukioshi_agent_jobtools::guard`, never here.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use yukioshi_agent_jobtools::{
    gate,
    guard::{self, Grant},
    tools::{ChildSpec, JobTools, Jobs, View},
};
use yukioshi_agent_protocol::*;
use yukioshi_agent_transport::Server;

use crate::{
    endpoint,
    history::History,
    params,
    table::{Call, ChildStart, Table},
};

/// Minutes a user's job may give to its children in all, when the user sets no limit for it.
const ROOT_MINUTES: u32 = 24 * 60;
const CHILD_LOST: &str = "its job tools were lost when the backend restarted; start the job again";

/// The endpoints and secrets of the jobs that have job tools. One per backend.
pub struct Family {
    root: PathBuf,
    /// The backend program, which serves the job tools to the agents.
    program: PathBuf,
    tools: Arc<JobTools<Hub>>,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    secrets: HashMap<JobId, String>,
    endpoints: HashMap<JobId, Endpoint>,
}

struct Endpoint {
    folder: PathBuf,
    socket: PathBuf,
    server: Server,
}

/// The job tools' view of the table: starts, steers and reads the child jobs.
pub struct Hub {
    table: Table,
}

impl Family {
    pub fn new(
        root: PathBuf,
        program: PathBuf,
        table: Table,
        limits: guard::Limits,
    ) -> Result<Self, String> {
        endpoint::reset(&root)?;
        let tools = Arc::new(JobTools::new(Hub { table }, limits));
        Ok(Self { root, program, tools, open: Mutex::default() })
    }

    /// Makes a job ready for its child jobs before its session opens, and says how its agent
    /// reaches them. A root job gets its secret and a grant from its own rights; a child keeps the
    /// secret the tools gave it. A child whose secret is gone (after a restart) cannot go on.
    /// The plan names the job's private endpoint folder, never the job's working folder.
    pub async fn prepare(
        &self,
        job: &JobId,
        child: bool,
        grant: impl FnOnce() -> Grant,
    ) -> Result<JobToolsPlan, String> {
        let secret = match self.secret(job) {
            Some(secret) => secret,
            None if child => return Err(CHILD_LOST.to_owned()),
            None => {
                let secret = self.tools.register_root(job.clone(), grant())?;
                lock(&self.open).secrets.insert(job.clone(), secret.clone());
                secret
            }
        };
        let (folder, endpoint) = self.serve(job).await?;
        Ok(JobToolsPlan { program: self.program.clone(), endpoint, folder, secret, child })
    }

    /// The secret a job's agent gets to call the job tools with.
    pub fn secret(&self, job: &JobId) -> Option<String> {
        lock(&self.open).secrets.get(job).cloned()
    }

    /// Keeps the secret of a child that the tools have just started.
    pub fn keep_child(&self, job: &JobId, child: &ChildStart) {
        lock(&self.open).secrets.insert(job.clone(), child.secret.clone());
    }

    /// Ends a job's rights. Returns every job below it that was still running, the job itself
    /// included, so that the table can end them too.
    pub fn end(&self, job: &JobId) -> Vec<JobId> {
        self.tools.end(job)
    }

    /// Ends the job's endpoint and removes its folder. Its secret stops working with the rights.
    pub async fn close(&self, job: &JobId) {
        let ended = {
            let mut open = lock(&self.open);
            open.secrets.remove(job);
            open.endpoints.remove(job)
        };
        let Some(ended) = ended else { return };
        if let Err(error) = ended.server.stop().await {
            tracing::warn!(job = %job, %error, "the job tools endpoint did not stop cleanly");
        }
        endpoint::remove_job_folder(&ended.folder);
    }

    /// The job's endpoint, opened once: it stays open while the job lives, across its sessions.
    /// The job's private folder and the socket inside it.
    async fn serve(&self, job: &JobId) -> Result<(PathBuf, PathBuf), String> {
        if let Some(open) = lock(&self.open).endpoints.get(job) {
            return Ok((open.folder.clone(), open.socket.clone()));
        }
        let (folder, socket) = endpoint::job_socket(&self.root, job)?;
        let server = gate::open(socket.clone(), self.tools.clone(), job.clone())
            .await
            .map_err(|error| format!("cannot open the job tools of {job}: {error}"))?;
        let endpoint = Endpoint { folder, socket: socket.clone(), server };
        let answer = (endpoint.folder.clone(), socket);
        lock(&self.open).endpoints.insert(job.clone(), endpoint);
        Ok(answer)
    }
}

/// The grant of a job the user started: its own rights, and the time and cost it may give away.
pub fn root_grant(policy: Policy, cwd: PathBuf, limits: Limits) -> Grant {
    Grant {
        policy,
        cwd,
        minutes: limits.minutes.unwrap_or(ROOT_MINUTES),
        cost_usd: limits.cost_usd,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[async_trait]
impl Jobs for Hub {
    async fn start(&self, child: &ChildSpec) -> Result<View, String> {
        let choice = agent_choice(child.agent)?;
        let agent = params::named(choice).ok_or("a child needs a named agent")?;
        let spec = child_spec(child, choice);
        let keep = ChildStart { id: child.id.clone(), secret: child.secret.as_str().to_owned() };
        let info = self
            .table
            .ask(|reply| Call::Start(Box::new((spec, agent, Some(keep))), reply))
            .await
            .and_then(|started| started)
            .map_err(|error| error.message)?;
        Ok(self.view_of(&info).await)
    }

    async fn send(&self, job: &JobId, message: &str) -> Result<(), String> {
        let message = message.to_owned();
        let sent = self
            .table
            .ask(|reply| Call::JobSend(job.clone(), message, reply))
            .await
            .and_then(|sent| sent);
        sent.map(|_| ()).map_err(|error| error.message)
    }

    async fn wait(&self, jobs: &[JobId], timeout: Duration) -> Result<Vec<View>, String> {
        let mut changed = self.table.changed.clone();
        let settled = async {
            loop {
                changed.borrow_and_update();
                let views = self.views(jobs).await?;
                if views.iter().any(is_settled) || changed.changed().await.is_err() {
                    return Ok(views);
                }
            }
        };
        match tokio::time::timeout(timeout, settled).await {
            Ok(views) => views,
            Err(_) => self.views(jobs).await,
        }
    }

    async fn view(&self, job: &JobId) -> Result<View, String> {
        let mut views = self.views(std::slice::from_ref(job)).await?;
        views.pop().ok_or_else(|| format!("there is no job {job}"))
    }

    async fn stop(&self, job: &JobId) -> Result<(), String> {
        let job = job.clone();
        let stopped = self.table.ask(|reply| Call::Stop(job, reply)).await.and_then(|r| r);
        stopped.map(|_| ()).map_err(|error| error.message)
    }
}

impl Hub {
    async fn views(&self, jobs: &[JobId]) -> Result<Vec<View>, String> {
        let ids = jobs.to_vec();
        let infos = self
            .table
            .ask(|reply| Call::Get(ids, reply))
            .await
            .and_then(|infos| infos)
            .map_err(|error| error.message)?;
        let mut views = Vec::with_capacity(infos.len());
        for info in &infos {
            views.push(self.view_of(info).await);
        }
        Ok(views)
    }

    async fn view_of(&self, info: &JobInfo) -> View {
        let text = match History::read(self.table.journal(), &info.id).await {
            Ok(history) => history.result(info).text,
            Err(error) => {
                tracing::warn!(job = %info.id, %error, "cannot read the job's text for a child");
                None
            }
        };
        View {
            id: info.id.clone(),
            state: state_name(info.state).to_owned(),
            text,
            agent: agent_name(info.agent).to_owned(),
        }
    }
}

fn is_settled(view: &View) -> bool {
    matches!(view.state.as_str(), "waiting" | "idle" | "done" | "failed" | "stopped")
}

fn state_name(state: JobState) -> &'static str {
    match state {
        JobState::Queued | JobState::Starting | JobState::Working | JobState::Held => "running",
        JobState::Waiting => "waiting",
        JobState::Idle => "idle",
        JobState::Done => "done",
        JobState::Failed => "failed",
        JobState::Stopped => "stopped",
    }
}

fn agent_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Antigravity => "antigravity",
        AgentKind::Opencode => "opencode",
    }
}

fn agent_choice(name: &str) -> Result<AgentChoice, String> {
    match name {
        "claude" => Ok(AgentChoice::Claude),
        "codex" => Ok(AgentChoice::Codex),
        "antigravity" => Ok(AgentChoice::Antigravity),
        "opencode" => Ok(AgentChoice::Opencode),
        other => Err(format!("unknown agent '{other}'")),
    }
}

/// The spec of a child: its rights, folder and limits are the grant's, never the tool's.
fn child_spec(child: &ChildSpec, agent: AgentChoice) -> JobSpec {
    JobSpec {
        client_id: None,
        agent,
        prompt: child.task.clone(),
        cwd: child.cwd.clone(),
        worktree: false,
        reserve_percent: None,
        model: None,
        effort: None,
        policy: child.policy.clone(),
        output_schema: None,
        limits: Limits { minutes: Some(child.minutes), turns: None, cost_usd: child.cost_usd },
        parent: Some(child.parent.clone()),
        resume: None,
        session: SessionChoice::Fresh,
        title: None,
        job_tools: true,
        // The table raises it to the parent's isolation when the child starts.
        isolation: Isolation::Sandbox,
    }
}
