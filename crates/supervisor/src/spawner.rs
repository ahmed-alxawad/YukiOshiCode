//! The `Spawner` of this crate: every child gets a record and a tree of its own.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use async_trait::async_trait;
use std::collections::BTreeMap;

/// The names that the user keeps for each agent, shared with the backend that changes them.
pub type KeptEnv = Arc<RwLock<BTreeMap<AgentKind, Vec<String>>>>;

use yukioshi_agent_protocol::{
    AgentError, AgentKind, AgentSandbox, ChildIo, Membership, ProcessSpec, SandboxPlan, Spawner,
};
use yukioshi_agent_sandbox::{Sandbox, SandboxError, Wrapped};

use crate::child::{self, ChildPipe};
use crate::env::is_named;
use crate::registry::Registry;
use crate::sweep;
use yukioshi_agent_protocol::AGENT_MARK_ENV;

/// Starts children for one backend. Only one backend may use a state folder at a time.
pub struct Supervisor {
    state_dir: PathBuf,
    registry: Arc<Registry>,
    /// None for a supervisor that only starts programs with a pipe (see `start_for_pipes`).
    sandbox: Option<Sandbox>,
    /// Names of the environment that the user keeps for each agent, from the user's own settings.
    /// Read at each spawn, so a change applies to the children started after it.
    kept_env: KeptEnv,
    /// The program that watches each child for the backend's death (see `watch`), where the
    /// system ends nothing by itself.
    #[cfg(unix)]
    watcher: Option<PathBuf>,
}

impl Supervisor {
    /// Ends the leftovers of a backend that died, then returns a supervisor for this run.
    /// Call it once, before any child is started. Every child runs in `sandbox`.
    pub fn start(state_dir: PathBuf, sandbox: Sandbox) -> Result<Supervisor, AgentError> {
        Supervisor::open(state_dir, Some(sandbox))
    }

    /// A supervisor without a sandbox, for the browser, which brings its own. It starts programs
    /// with `spawn_with_pipe` only: `spawn` and `spawn_for` are refused.
    pub fn start_for_pipes(state_dir: PathBuf) -> Result<Supervisor, AgentError> {
        Supervisor::open(state_dir, None)
    }

    fn open(state_dir: PathBuf, sandbox: Option<Sandbox>) -> Result<Supervisor, AgentError> {
        sweep::sweep_leftovers(&state_dir)?;
        Ok(Supervisor {
            state_dir,
            registry: Arc::new(Registry::default()),
            sandbox,
            kept_env: KeptEnv::default(),
            #[cfg(unix)]
            watcher: None,
        })
    }

    /// Names of the environment each agent keeps although they look like secrets. Only the user's
    /// own settings may give them.
    pub fn with_kept_env(self, kept_env: BTreeMap<AgentKind, Vec<String>>) -> Supervisor {
        *self.kept_env.write().unwrap_or_else(PoisonError::into_inner) = kept_env;
        self
    }

    /// Gives every child started from now on a watcher that ends its tree if this process dies.
    /// `program` must call `run_watcher` with its arguments. Only needed on macOS.
    #[cfg(unix)]
    pub fn with_exit_watcher(mut self, program: PathBuf) -> Supervisor {
        self.watcher = Some(program);
        self
    }

    /// The names the user keeps, as a handle that the backend changes when the user's settings change.
    pub fn kept_env_handle(&self) -> KeptEnv {
        self.kept_env.clone()
    }

    /// The spec of a child for `agent`, with the names in force now added to it.
    fn kept_spec(&self, spec: ProcessSpec, agent: AgentKind) -> ProcessSpec {
        let kept = self.kept_env.read().unwrap_or_else(PoisonError::into_inner);
        with_kept_names(spec, &kept, agent)
    }

    fn sandbox(&self) -> Result<&Sandbox, AgentError> {
        self.sandbox
            .as_ref()
            .ok_or_else(|| invalid("this supervisor starts programs with a pipe only".to_owned()))
    }

    /// Like `spawn`, and gives the child a second pipe: it reads input on fd 3 and writes its
    /// answers on fd 4. Not wrapped in a sandbox, so only a supervisor without one may do it.
    pub async fn spawn_with_pipe(
        &self,
        spec: ProcessSpec,
    ) -> Result<(ChildIo, ChildPipe), AgentError> {
        if self.sandbox.is_some() {
            return Err(invalid("a sandboxed supervisor starts no program with a pipe".to_owned()));
        }
        check_spec(&spec)?;
        let spec = started_directly(spec)?;
        let (token, record) = self.new_record()?;
        let wrapped = Wrapped { spec, lease: Default::default() };
        let (io, pipe) = self.start_child(&token, record, wrapped, true).await?;
        let pipe = pipe.ok_or_else(|| {
            AgentError::Protocol("the extra pipe of the new child is missing".into())
        })?;
        Ok((io, pipe))
    }

    /// Answers whether a process belongs to a child this supervisor started and still tracks.
    pub fn membership(&self) -> Arc<dyn Membership> {
        self.registry.clone()
    }
}

#[async_trait]
impl Spawner for Supervisor {
    async fn agent_sandbox(
        &self,
        cwd: &Path,
        plan: &SandboxPlan,
    ) -> Result<AgentSandbox, AgentError> {
        self.sandbox()?.agent_sandbox(cwd, plan).await.map_err(sandbox_error)
    }

    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        check_spec(&spec)?;
        let spec = started_directly(spec)?;
        let sandbox = self.sandbox()?;
        let (token, record) = self.new_record()?;
        match sandbox.wrap(spec).await {
            Ok(wrapped) => Ok(self.start_child(&token, record, wrapped, false).await?.0),
            Err(error) => {
                sweep::forget(&record);
                Err(sandbox_error(error))
            }
        }
    }

    async fn spawn_for(
        &self,
        spec: ProcessSpec,
        plan: &SandboxPlan,
    ) -> Result<ChildIo, AgentError> {
        check_spec(&spec)?;
        let spec = self.kept_spec(started_directly(spec)?, plan.agent);
        let sandbox = self.sandbox()?;
        let (token, record) = self.new_record()?;
        match sandbox.wrap_plan(spec, plan).await {
            Ok(wrapped) => Ok(self.start_child(&token, record, wrapped, false).await?.0),
            Err(error) => {
                sweep::forget(&record);
                Err(sandbox_error(error))
            }
        }
    }
}

impl Supervisor {
    /// The token and the record of a child. The record exists before anything of the child is made,
    /// so that a crash at any later point leaves what the next start needs.
    fn new_record(&self) -> Result<(String, PathBuf), AgentError> {
        let token = sweep::new_token();
        let record = sweep::record(&self.state_dir, &token)?;
        Ok((token, record))
    }

    /// Starts a wrapped child. Its placeholders are written into the record first, and the lease
    /// lives as long as the child does.
    async fn start_child(
        &self,
        token: &str,
        record: PathBuf,
        wrapped: Wrapped,
        extra_pipe: bool,
    ) -> Result<(ChildIo, Option<ChildPipe>), AgentError> {
        if let Err(error) = sweep::note_placeholders(&record, wrapped.lease.paths()) {
            sweep::forget(&record);
            return Err(error.into());
        }
        let monitored = self.sandbox.as_ref().is_some_and(Sandbox::keeps_monitor);
        let started = child::start(
            wrapped,
            token,
            record.clone(),
            &self.registry,
            monitored,
            extra_pipe,
            #[cfg(unix)]
            self.watcher.as_deref(),
        );
        match started.await {
            Ok(started) => Ok(started),
            Err(error) => {
                sweep::forget(&record);
                Err(error)
            }
        }
    }
}

/// Adds the names the user keeps for this agent to the spec. Other agents' names are never added.
fn with_kept_names(
    mut spec: ProcessSpec,
    kept_env: &BTreeMap<AgentKind, Vec<String>>,
    agent: AgentKind,
) -> ProcessSpec {
    if let Some(names) = kept_env.get(&agent) {
        spec.env_keep.extend(names.iter().cloned());
    }
    spec
}

fn check_spec(spec: &ProcessSpec) -> Result<(), AgentError> {
    if !spec.program.is_absolute() {
        return Err(invalid(format!(
            "the program must be an absolute path: {}",
            spec.program.display()
        )));
    }
    if spec.env_set.keys().any(|key| is_named(key, &[AGENT_MARK_ENV])) {
        return Err(invalid(format!(
            "{AGENT_MARK_ENV} is set by the supervisor and cannot be given"
        )));
    }
    Ok(())
}

/// On Windows a `.cmd` shim becomes the program it starts, before the sandbox sees it.
fn started_directly(spec: ProcessSpec) -> Result<ProcessSpec, AgentError> {
    if !cfg!(windows) {
        return Ok(spec);
    }
    crate::path::unshim(spec, &std::env::var_os("PATH").unwrap_or_default())
}

/// The sandbox's reason goes to the caller unchanged: it says what the user can do about it.
fn sandbox_error(error: SandboxError) -> AgentError {
    let kind = match error {
        SandboxError::Refused(_) => io::ErrorKind::InvalidInput,
        SandboxError::Unavailable { .. } => io::ErrorKind::Unsupported,
        SandboxError::Io(_) => io::ErrorKind::Other,
    };
    AgentError::Io(io::Error::new(kind, error.to_string()))
}

fn invalid(message: String) -> AgentError {
    AgentError::Io(io::Error::new(io::ErrorKind::InvalidInput, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ProcessSpec {
        ProcessSpec {
            program: PathBuf::from("/usr/bin/true"),
            args: Vec::new(),
            cwd: PathBuf::from("/"),
            env_set: BTreeMap::new(),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        }
    }

    /// A name the user drops is not added by the next spawn, and a name added is.
    #[test]
    fn the_kept_names_in_force_are_the_ones_each_spawn_gets() {
        use yukioshi_agent_sandbox::{Layout, Setting};
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout {
            home: dir.path().join("home"),
            backend: dir.path().join("backend"),
            job_tools: dir.path().join("jobs"),
        };
        let supervisor =
            Supervisor::start(dir.path().join("state"), Sandbox::new(Setting::On, layout)).unwrap();
        let kept = supervisor.kept_env_handle();
        *kept.write().unwrap() = BTreeMap::from([(AgentKind::Claude, vec!["AWS_PROFILE".into()])]);
        assert_eq!(supervisor.kept_spec(spec(), AgentKind::Claude).env_keep, ["AWS_PROFILE"]);
        kept.write().unwrap().clear();
        assert!(
            supervisor.kept_spec(spec(), AgentKind::Claude).env_keep.is_empty(),
            "a dropped name is not kept by the next spawn"
        );
    }

    #[test]
    fn a_kept_name_reaches_only_the_agent_it_is_kept_for() {
        let kept = BTreeMap::from([(AgentKind::Claude, vec!["AWS_PROFILE".to_owned()])]);
        let claude = with_kept_names(spec(), &kept, AgentKind::Claude);
        let codex = with_kept_names(spec(), &kept, AgentKind::Codex);
        assert_eq!(claude.env_keep, vec!["AWS_PROFILE".to_owned()]);
        assert!(codex.env_keep.is_empty(), "codex must not get claude's names");
    }
}
