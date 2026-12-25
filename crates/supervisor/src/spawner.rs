//! The `Spawner` of this crate: every child gets a record and a tree of its own.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use yukioshi_agent_protocol::{AgentError, ChildIo, Membership, ProcessSpec, Spawner};

use crate::child;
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
}

#[async_trait]
impl Spawner for Supervisor {
    async fn spawn(&self, spec: ProcessSpec) -> Result<ChildIo, AgentError> {
        check_spec(&spec)?;
        let token = sweep::new_token();
        let record = sweep::record(&self.state_dir, &token)?;
        match child::start(&spec, &token, record.clone(), &self.registry).await {
            Ok(io) => Ok(io),
            Err(error) => {
                sweep::forget(&record);
                Err(error)
            }
        }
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
