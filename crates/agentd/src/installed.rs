//! An agent that may be installed at any time: its program is looked for when it is needed, so a
//! backend that runs for weeks sees a new installation.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use tokio::sync::mpsc;
use yukioshi_agent_protocol::{
    Adapter, AdapterEvent, AgentError, AgentInfo, AgentKind, Session, SessionSpec, UsageReport,
};
use yukioshi_agent_supervisor::find_program;

type Build = Box<dyn Fn(PathBuf) -> Arc<dyn Adapter> + Send + Sync>;

pub struct Installed {
    kind: AgentKind,
    name: &'static str,
    /// Chosen by the user's configuration: a name for PATH, or a full path. None means `name`.
    program: Option<String>,
    build: Build,
    found: Mutex<Option<Arc<dyn Adapter>>>,
}

impl Installed {
    pub fn adapter(
        kind: AgentKind,
        name: &'static str,
        program: Option<String>,
        build: impl Fn(PathBuf) -> Arc<dyn Adapter> + Send + Sync + 'static,
    ) -> Arc<dyn Adapter> {
        Arc::new(Self { kind, name, program, build: Box::new(build), found: Mutex::default() })
    }

    fn get(&self) -> Result<Arc<dyn Adapter>, AgentError> {
        let mut found =
            self.found.lock().map_err(|_| AgentError::Exited("an adapter lock broke".into()))?;
        if let Some(adapter) = found.as_ref() {
            return Ok(adapter.clone());
        }
        let adapter = (self.build)(self.locate()?);
        *found = Some(adapter.clone());
        Ok(adapter)
    }

    /// A full path is used as it is, once it is a file; a name is looked up in PATH.
    fn locate(&self) -> Result<PathBuf, AgentError> {
        match self.program.as_deref() {
            Some(program) if Path::new(program).is_absolute() => {
                let path = PathBuf::from(program);
                if path.is_file() {
                    Ok(path)
                } else {
                    Err(AgentError::NotInstalled(self.name.to_owned()))
                }
            }
            Some(name) => find_program(name),
            None => find_program(self.name),
        }
    }
}

#[async_trait]
impl Adapter for Installed {
    fn kind(&self) -> AgentKind {
        self.kind
    }

    async fn probe(&self) -> Result<AgentInfo, AgentError> {
        self.get()?.probe().await
    }

    async fn open(
        &self,
        spec: SessionSpec,
        events: mpsc::Sender<AdapterEvent>,
    ) -> Result<Box<dyn Session>, AgentError> {
        self.get()?.open(spec, events).await
    }

    async fn usage(&self) -> Result<UsageReport, AgentError> {
        self.get()?.usage().await
    }

    async fn shutdown(&self) {
        let found = self.found.lock().ok().and_then(|found| found.clone());
        if let Some(adapter) = found {
            adapter.shutdown().await;
        }
    }
}
