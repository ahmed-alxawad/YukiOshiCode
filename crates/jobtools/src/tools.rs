//! The six job tools, as the backend runs them. Every call first finds the caller's job from its
//! secret, then the guard decides, and only then does a job change. The tool's arguments never
//! choose a folder, a policy or a parent.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use yukioshi_agent_protocol::{JobId, Policy};

use crate::guard::{Grant, Limits, Tree};
use crate::sanitize;
use crate::secret::Secret;

/// Most jobs one `job_wait` call may name.
const MAX_IDS: usize = 10;
const MAX_TASK_CHARS: usize = 20_000;
const MAX_MESSAGE_CHARS: usize = 8_000;
const DEFAULT_READ_TOKENS: usize = 1_000;
const MAX_READ_TOKENS: usize = 4_000;
const DEFAULT_WAIT_SECONDS: u64 = 60;
const MAX_WAIT_SECONDS: u64 = 300;

/// What a job tool asks of the backend's job engine. The engine implements it; tests use a fake.
#[async_trait]
pub trait Jobs: Send + Sync {
    async fn start(&self, child: &ChildSpec) -> Result<View, String>;
    async fn send(&self, job: &JobId, message: &str) -> Result<(), String>;
    async fn wait(&self, jobs: &[JobId], timeout: Duration) -> Result<Vec<View>, String>;
    async fn view(&self, job: &JobId) -> Result<View, String>;
    /// Stops one job. The guard lists the jobs below it, and each of them is stopped too.
    async fn stop(&self, job: &JobId) -> Result<(), String>;
}

/// A child the backend is about to start. Everything but the task is the parent's.
#[derive(Debug, Clone, PartialEq)]
pub struct ChildSpec {
    pub id: JobId,
    /// The child's own secret, to hand to its agent through the environment and nothing else.
    pub secret: Secret,
    pub parent: JobId,
    pub agent: &'static str,
    pub task: String,
    pub tier: &'static str,
    pub policy: Policy,
    pub cwd: PathBuf,
    pub minutes: u32,
    pub cost_usd: Option<f64>,
}

/// A job as the engine reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub id: JobId,
    /// `running`, `waiting`, `idle`, `done`, `failed` or `stopped`.
    pub state: String,
    pub text: Option<String>,
    pub agent: String,
}

/// Job tools for one job family. Built by the backend; the MCP server only relays to it.
pub struct JobTools<J: Jobs> {
    tree: Mutex<Tree>,
    jobs: J,
    next: Mutex<u64>,
    /// Jobs that a stop could not stop yet, each with the job whose stop left it: a stop of that
    /// job, asked again, tries them once more.
    unstopped: Mutex<Vec<(JobId, JobId)>>,
}

impl<J: Jobs> JobTools<J> {
    pub fn new(jobs: J, limits: Limits) -> Self {
        Self {
            tree: Mutex::new(Tree::new(limits)),
            jobs,
            next: Mutex::new(0),
            unstopped: Mutex::new(Vec::new()),
        }
    }

    /// Registers a job the user started, with the rights it was started with, and returns the
    /// secret the backend hands to that job's agent.
    pub fn register_root(&self, job: JobId, grant: Grant) -> Result<String, String> {
        lock(&self.tree).add_root(job, grant)
    }

    /// Whether the secret belongs to a job that still runs.
    pub fn is_live(&self, secret: &str) -> bool {
        lock(&self.tree).authenticate(secret).is_some()
    }

    /// Ends a job and every job below it. Returns the ids the engine must stop, including the
    /// children whose stop failed earlier, because their parent has ended and only this call
    /// can still hand them out again.
    pub fn end(&self, job: &JobId) -> Vec<JobId> {
        let mut ended = lock(&self.tree).end(job);
        lock(&self.unstopped).retain(|(root, id)| {
            if root != job {
                return true;
            }
            if !ended.contains(id) {
                ended.push(id.clone());
            }
            false
        });
        ended
    }

    /// Whether the secret belongs to the job whose endpoint it came to, and that job still runs.
    pub fn is_live_at(&self, endpoint: &JobId, secret: &str) -> bool {
        lock(&self.tree).authenticate(secret).is_some_and(|caller| &caller == endpoint)
    }

    /// Runs one tool call that came to the endpoint of `endpoint`. Each job's endpoint serves that
    /// job only, so a secret of another job is refused here, even if it is valid elsewhere.
    pub async fn call_at(
        &self,
        endpoint: &JobId,
        secret: &str,
        tool: &str,
        args: &Value,
    ) -> Result<String, String> {
        if !self.is_live_at(endpoint, secret) {
            return Err("this secret is not for this job's endpoint".into());
        }
        self.call(secret, tool, args).await
    }

    /// Runs one tool call for the job that owns `secret`. The error text is shown to the agent.
    pub async fn call(&self, secret: &str, tool: &str, args: &Value) -> Result<String, String> {
        let caller = lock(&self.tree)
            .authenticate(secret)
            .ok_or("no job tools for this secret: it is wrong or its job has ended")?;
        match tool {
            "job_start" => self.start(&caller, args).await,
            "job_send" => self.send(&caller, args).await,
            "job_wait" => self.wait(&caller, args).await,
            "job_read" => self.read(&caller, args).await,
            "job_stop" => self.stop(&caller, args).await,
            "job_list" => Ok(self.list(&caller)),
            other => Err(format!(
                "unknown job tool '{other}'; use job_start, job_send, job_wait, job_read, job_stop or job_list"
            )),
        }
    }

    async fn start(&self, caller: &JobId, args: &Value) -> Result<String, String> {
        let agent = agent_arg(args)?;
        let task = text_arg(args, &["task", "prompt", "message"])
            .ok_or("job_start needs a task: say what the job must do")?;
        if task.chars().count() > MAX_TASK_CHARS {
            return Err(format!(
                "the task is longer than {MAX_TASK_CHARS} characters; write it to a file and name the file"
            ));
        }
        let tier = tier_arg(args)?;
        let requested = minutes_arg(args);
        let (id, grant, secret) = {
            let mut tree = lock(&self.tree);
            let id = self.next_id(&tree);
            let (grant, secret) =
                tree.start_child(caller, id.clone(), requested).map_err(|r| r.0)?;
            (id, grant, secret)
        };
        let child = ChildSpec {
            id: id.clone(),
            secret: Secret::new(secret),
            parent: caller.clone(),
            agent,
            task,
            tier,
            policy: grant.policy,
            cwd: grant.cwd,
            minutes: grant.minutes,
            cost_usd: grant.cost_usd,
        };
        match self.jobs.start(&child).await {
            Ok(view) => {
                // The parent may have ended while the engine was starting the child. Its stop
                // then came too early, so the child is stopped here, once it runs.
                if !lock(&self.tree).is_running(&id) {
                    // A stop that fails is kept for `end`, which hands the child out again.
                    if self.jobs.stop(&id).await.is_err() {
                        lock(&self.unstopped).push((caller.clone(), id.clone()));
                    }
                    return Err("the parent job ended while this job was starting".into());
                }
                Ok(json!({"id": view.id, "state": view.state}).to_string())
            }
            Err(error) => {
                lock(&self.tree).abandon(&id);
                Err(error)
            }
        }
    }

    async fn send(&self, caller: &JobId, args: &Value) -> Result<String, String> {
        let target = one_id(args)?;
        lock(&self.tree).may_control(caller, &target).map_err(|r| r.0)?;
        let message =
            text_arg(args, &["message", "task", "text"]).ok_or("job_send needs a message")?;
        if message.chars().count() > MAX_MESSAGE_CHARS {
            return Err(format!("the message is longer than {MAX_MESSAGE_CHARS} characters"));
        }
        // The engine refuses a job that waits for the user, in the same step as the send.
        self.jobs.send(&target, &message).await?;
        Ok(json!({"id": target, "state": "sent"}).to_string())
    }

    async fn wait(&self, caller: &JobId, args: &Value) -> Result<String, String> {
        let ids = ids_arg(args)?;
        for id in &ids {
            lock(&self.tree).may_control(caller, id).map_err(|r| r.0)?;
        }
        let seconds = number_arg(args, "timeout_s")
            .unwrap_or(DEFAULT_WAIT_SECONDS)
            .clamp(1, MAX_WAIT_SECONDS);
        let views = self.jobs.wait(&ids, Duration::from_secs(seconds)).await?;
        Ok(Value::Array(views.iter().map(view_json).collect()).to_string())
    }

    async fn read(&self, caller: &JobId, args: &Value) -> Result<String, String> {
        let target = one_id(args)?;
        lock(&self.tree).may_control(caller, &target).map_err(|r| r.0)?;
        let tokens = number_arg(args, "max_tokens")
            .map_or(DEFAULT_READ_TOKENS, |n| n as usize)
            .clamp(1, MAX_READ_TOKENS);
        let view = self.jobs.view(&target).await?;
        Ok(view_json_with(&view, tokens).to_string())
    }

    async fn stop(&self, caller: &JobId, args: &Value) -> Result<String, String> {
        let target = one_id(args)?;
        lock(&self.tree).may_control(caller, &target).map_err(|r| r.0)?;
        let ended = lock(&self.tree).end(&target);
        // Every job is tried, even when one fails: the tree has already let go of all of them.
        let mut to_stop = ended.clone();
        to_stop.extend(
            lock(&self.unstopped)
                .iter()
                .filter(|(root, _)| *root == target)
                .map(|(_, job)| job.clone()),
        );
        let mut failed: Vec<(JobId, String)> = Vec::new();
        for id in &to_stop {
            if let Err(error) = self.jobs.stop(id).await {
                failed.push((id.clone(), error));
            }
        }
        {
            let mut pending = lock(&self.unstopped);
            pending.retain(|(root, _)| *root != target);
            pending.extend(failed.iter().map(|(id, _)| (target.clone(), id.clone())));
        }
        if failed.is_empty() {
            return Ok(
                json!({"id": target, "state": "stopped", "stopped": to_stop.len()}).to_string()
            );
        }
        let names: Vec<String> =
            failed.iter().map(|(id, error)| format!("{id} ({error})")).collect();
        Err(format!(
            "{} of {} jobs did not stop: {}. Ask again with the same id to retry them.",
            failed.len(),
            to_stop.len(),
            names.join(", ")
        ))
    }

    fn list(&self, caller: &JobId) -> String {
        let tree = lock(&self.tree);
        let jobs: Vec<Value> = tree
            .children(caller)
            .into_iter()
            .map(|id| json!({"id": id, "state": if tree.is_running(&id) { "running" } else { "ended" }}))
            .collect();
        Value::Array(jobs).to_string()
    }

    /// A job id that the tree does not hold yet.
    fn next_id(&self, tree: &Tree) -> JobId {
        loop {
            let mut next = lock(&self.next);
            *next += 1;
            let id = format!("j{next}");
            if !tree.knows(&id) {
                return id;
            }
        }
    }
}

fn view_json(view: &View) -> Value {
    view_json_with(view, DEFAULT_READ_TOKENS)
}

fn view_json_with(view: &View, tokens: usize) -> Value {
    let text = view.text.as_deref().map(|text| {
        let (cut, was_cut) = sanitize::cut(&sanitize::clean(text), tokens);
        let mut shown = sanitize::wrap(&view.id, &view.agent, &cut);
        if was_cut {
            shown
                .push_str(&format!("\n[cut at {tokens} tokens; the full text stays in the store]"));
        }
        shown
    });
    // A job without text has no `text` field: an absent field means the same as null.
    let mut shown = json!({"id": view.id, "state": view.state});
    if let Some(text) = text {
        shown["text"] = Value::String(text);
    }
    shown
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A panic in one call must not stop every later call: the data is still consistent.
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The agent names a job may use, with the spellings people use for them.
fn agent_arg(args: &Value) -> Result<&'static str, String> {
    let raw = text_arg(args, &["agent"])
        .ok_or("job_start needs an agent: claude, codex, antigravity or opencode")?;
    let key: String = raw.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    match key.as_str() {
        "claude" | "claudecode" => Ok("claude"),
        "codex" => Ok("codex"),
        "antigravity" | "agy" => Ok("antigravity"),
        "opencode" => Ok("opencode"),
        _ => Err(format!("unknown agent '{raw}': use claude, codex, antigravity or opencode")),
    }
}

fn tier_arg(args: &Value) -> Result<&'static str, String> {
    match text_arg(args, &["tier"]).map(|t| t.to_lowercase()).as_deref() {
        None | Some("default") => Ok("default"),
        Some("small") => Ok("small"),
        Some("large") => Ok("large"),
        Some(other) => Err(format!("unknown tier '{other}': use small, default or large")),
    }
}

fn text_arg(args: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| args.get(*key).and_then(Value::as_str))
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// A number, or a text that holds one: agents send both.
fn number_arg(args: &Value, key: &str) -> Option<u64> {
    let value = args.get(key)?;
    value.as_u64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn minutes_arg(args: &Value) -> Option<u32> {
    number_arg(args, "max_minutes").and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0)
}

fn one_id(args: &Value) -> Result<JobId, String> {
    match ids_arg(args)?.as_slice() {
        [id] => Ok(id.clone()),
        _ => Err("name one job id, such as j2".to_string()),
    }
}

/// Job ids as a list, a comma-separated text or one id.
fn ids_arg(args: &Value) -> Result<Vec<JobId>, String> {
    let raw = args
        .get("ids")
        .or_else(|| args.get("id"))
        .or_else(|| args.get("job"))
        .or_else(|| args.get("job_id"));
    let mut ids: Vec<JobId> = match raw {
        Some(Value::Array(items)) => {
            items.iter().filter_map(Value::as_str).map(str::to_string).collect()
        }
        Some(Value::String(text)) => {
            text.split([',', ' ']).filter(|s| !s.is_empty()).map(str::to_string).collect()
        }
        _ => Vec::new(),
    };
    ids.retain(|id| !id.trim().is_empty());
    if ids.is_empty() {
        return Err("name the job ids, such as [\"j2\"]".to_string());
    }
    if ids.len() > MAX_IDS {
        return Err(format!("name at most {MAX_IDS} job ids in one call"));
    }
    Ok(ids)
}

/// The names of the tools. The handbook is the seventh, and the only one a job without a live
/// secret gets.
pub const TOOL_NAMES: [&str; 7] =
    ["job_start", "job_send", "job_wait", "job_read", "job_stop", "job_list", "handbook"];

/// The tool list the MCP server answers with. Short texts and few parameters: every token here
/// is paid on every turn of every agent that has the server.
pub fn definitions(live: bool) -> Value {
    let agent = json!({"type": "string", "description": "claude, codex, antigravity or opencode"});
    let id = json!({"type": "string", "description": "job id, such as j2"});
    let ids = json!({"type": "array", "items": {"type": "string"}});
    let handbook = json!({"name": "handbook", "description": "Look up how to run an agent's command. Ask in plain words, or give an id.",
         "inputSchema": {"type": "object", "properties": {"question": {"type": "string"}, "id": {"type": "string"}}}});
    if !live {
        return json!([handbook]);
    }
    json!([
        {"name": "job_start", "description": "Start a job of another agent in your folder. Returns its id.",
         "inputSchema": {"type": "object", "properties": {
             "agent": agent, "task": {"type": "string"},
             "tier": {"type": "string", "enum": ["small", "default", "large"]},
             "max_minutes": {"type": "integer"}}, "required": ["agent", "task"]}},
        {"name": "job_send", "description": "Send a follow-up message to one of your jobs.",
         "inputSchema": {"type": "object", "properties": {"id": id, "message": {"type": "string"}},
             "required": ["id", "message"]}},
        {"name": "job_wait", "description": "Wait until one of your jobs ends or asks, then return states.",
         "inputSchema": {"type": "object", "properties": {"ids": ids, "timeout_s": {"type": "integer"}},
             "required": ["ids"]}},
        {"name": "job_read", "description": "Read what a job said so far. Long text is cut. Stored output is returned with secrets masked.",
         "inputSchema": {"type": "object", "properties": {"id": id, "max_tokens": {"type": "integer"}},
             "required": ["id"]}},
        {"name": "job_stop", "description": "Stop one of your jobs and the jobs below it.",
         "inputSchema": {"type": "object", "properties": {"id": id}, "required": ["id"]}},
        {"name": "job_list", "description": "List your jobs and their states.",
         "inputSchema": {"type": "object", "properties": {}}},
        handbook
    ])
}
