//! The `Spawner` of this crate: every child gets a record and a tree of its own.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use yukioshi_agent_protocol::{AgentError, ChildIo, Membership, ProcessSpec, Spawner};

use crate::child::{self, ChildPipe};
use crate::env::is_named;
use crate::registry::Registry;
use crate::sweep;
use yukioshi_agent_protocol::AGENT_MARK_ENV;

/// Starts children for one backend. Only one backend may use a state folder at a time.
pub struct Supervisor {
    state_dir: PathBuf,
    registry: Arc<Registry>,
}

impl Supervisor {
    /// Ends the leftovers of a backend that died, then returns a supervisor for this run.
    /// Call it once, before any child is started.
    pub fn start(state_dir: PathBuf) -> Result<Supervisor, AgentError> {
        sweep::sweep_leftovers(&state_dir)?;
        Ok(Supervisor { state_dir, registry: Arc::new(Registry::default()) })
    }

    /// Answers whether a process belongs to a child this supervisor started and still tracks.
    pub fn membership(&self) -> Arc<dyn Membership> {
        self.registry.clone()
    }

    /// Like `spawn`, and gives the child a second pipe: it reads input on fd 3 and writes
    /// its answers on fd 4.
    pub async fn spawn_with_pipe(
        &self,
        spec: ProcessSpec,
    ) -> Result<(ChildIo, ChildPipe), AgentError> {
        let (io, pipe) = self.start_child(spec, true).await?;
        let pipe = pipe.ok_or_else(|| {
            AgentError::Protocol("the extra pipe of the new child is missing".into())
        })?;
        Ok((io, pipe))
    }

    async fn start_child(
        &self,
        spec: ProcessSpec,
        extra_pipe: bool,
    ) -> Result<(ChildIo, Option<ChildPipe>), AgentError> {
        check_spec(&spec)?;
        let token = sweep::new_token();
        let record = sweep::record(&self.state_dir, &token)?;
        match child::start(&spec, &token, record.clone(), &self.registry, extra_pipe).await {
            Ok(started) => Ok(started),
            Err(error) => {
                sweep::forget(&record);
                Err(error)
            }
        }
    }
}

#[async_trait]
impl Spawner for Supervisor {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        let (io, _) = self.start_child(spec, false).await?;
        Ok(io)
    }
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

fn invalid(message: String) -> AgentError {
    AgentError::Io(io::Error::new(io::ErrorKind::InvalidInput, message))
}
