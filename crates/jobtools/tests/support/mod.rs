//! Shared by several test files, so not every helper is used by each of them.
#![allow(dead_code)]

//! A fake engine that records what the job tools ask of it, and the relay that a child's MCP
//! server uses to reach the backend.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use yukioshi_agent_jobtools::guard::{Grant, Limits};
use yukioshi_agent_jobtools::mcp::Forward;
use yukioshi_agent_jobtools::tools::{ChildSpec, JobTools, Jobs, View};
use yukioshi_agent_protocol::{Action, Effect, JobId, Policy, PolicyRule};

/// A function that runs while the fake engine starts a job.
pub type StartHook = Box<dyn FnMut() + Send>;

/// The engine's side of a test. Clones share the same record of what happened.
#[derive(Clone, Default)]
pub struct Fake {
    pub started: Arc<Mutex<Vec<ChildSpec>>>,
    pub views: Arc<Mutex<HashMap<JobId, View>>>,
    pub stopped: Arc<Mutex<Vec<JobId>>>,
    pub fail_start: bool,
    /// Jobs whose stop the engine refuses.
    pub refuse_stop: Arc<Mutex<Vec<JobId>>>,
    /// Runs while the engine starts a job, so that a test can end a parent in that moment.
    pub during_start: Arc<Mutex<Option<StartHook>>>,
}

impl Fake {
    pub fn started(&self) -> Vec<ChildSpec> {
        self.started.lock().unwrap().clone()
    }

    pub fn stopped(&self) -> Vec<JobId> {
        self.stopped.lock().unwrap().clone()
    }

    pub fn set_view(&self, view: View) {
        self.views.lock().unwrap().insert(view.id.clone(), view);
    }
}

#[async_trait]
impl Jobs for Fake {
    async fn start(&self, child: &ChildSpec) -> Result<View, String> {
        if self.fail_start {
            return Err("the engine refused".to_string());
        }
        if let Some(hook) = self.during_start.lock().unwrap().as_mut() {
            hook();
        }
        let view = View {
            id: child.id.clone(),
            state: "running".into(),
            text: None,
            agent: child.agent.into(),
        };
        self.views.lock().unwrap().insert(child.id.clone(), view.clone());
        self.started.lock().unwrap().push(child.clone());
        Ok(view)
    }
    async fn send(&self, job: &JobId, _message: &str) -> Result<(), String> {
        // The engine refuses a waiting job in the same step as the send; the fake does the same.
        if self.view(job).await?.state == "waiting" {
            return Err(format!(
                "job {job} waits for an answer from the user; only the user can answer it"
            ));
        }
        Ok(())
    }
    async fn wait(&self, jobs: &[JobId], _timeout: Duration) -> Result<Vec<View>, String> {
        let views = self.views.lock().unwrap();
        Ok(jobs.iter().filter_map(|id| views.get(id).cloned()).collect())
    }
    async fn view(&self, job: &JobId) -> Result<View, String> {
        self.views.lock().unwrap().get(job).cloned().ok_or_else(|| "unknown job".to_string())
    }
    async fn stop(&self, job: &JobId) -> Result<(), String> {
        self.stopped.lock().unwrap().push(job.clone());
        if self.refuse_stop.lock().unwrap().contains(job) {
            return Err("the engine refused the stop".to_string());
        }
        if let Some(view) = self.views.lock().unwrap().get_mut(job) {
            view.state = "stopped".into();
        }
        Ok(())
    }
}

pub fn grant(minutes: u32, cost: Option<f64>) -> Grant {
    Grant {
        policy: Policy::default(),
        cwd: PathBuf::from("/work/project"),
        minutes,
        cost_usd: cost,
    }
}

pub fn tools(fake: Fake, limits: Limits) -> JobTools<Fake> {
    JobTools::new(fake, limits)
}

/// Gives the job's MCP server a view of the backend, with the job's own secret.
pub struct Relay {
    pub tools: Arc<JobTools<Fake>>,
    pub secret: String,
}

#[async_trait]
impl Forward for Relay {
    async fn call(&self, tool: &str, args: &Value) -> Result<String, String> {
        self.tools.call(&self.secret, tool, args).await
    }
}

pub fn deny_jobs() -> Policy {
    Policy {
        rules: vec![PolicyRule {
            action: Action::Tool,
            pattern: "*job_start*".into(),
            effect: Effect::Deny,
        }],
        ..Policy::default()
    }
}
