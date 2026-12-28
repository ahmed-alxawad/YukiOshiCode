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

/// The program of an agent as the user chose it: a name for PATH, a full path, or none for the
/// agent's own name. Shared with the backend, which changes it when the user's settings change.
pub type ProgramSlot = Arc<Mutex<Option<String>>>;

/// The adapter built for one program.
struct Built {
    program: Option<String>,
    adapter: Arc<dyn Adapter>,
}

pub struct Installed {
    kind: AgentKind,
    name: &'static str,
    program: ProgramSlot,
    build: Build,
    found: Mutex<Option<Built>>,
    /// Adapters that a changed program replaced. Sessions may still run on them, so they end with the
    /// backend, and not before.
    retired: Mutex<Vec<Arc<dyn Adapter>>>,
}

impl Installed {
    pub fn adapter(
        kind: AgentKind,
        name: &'static str,
        program: ProgramSlot,
        build: impl Fn(PathBuf) -> Arc<dyn Adapter> + Send + Sync + 'static,
    ) -> Arc<dyn Adapter> {
        Arc::new(Self {
            kind,
            name,
            program,
            build: Box::new(build),
            found: Mutex::default(),
            retired: Mutex::default(),
        })
    }

    /// The adapter for the program in force now. A changed program builds a new one; the old one is
    /// kept until the backend ends.
    fn get(&self) -> Result<Arc<dyn Adapter>, AgentError> {
        let program = self
            .program
            .lock()
            .map_err(|_| AgentError::Exited("an adapter lock broke".into()))?
            .clone();
        let mut found =
            self.found.lock().map_err(|_| AgentError::Exited("an adapter lock broke".into()))?;
        if let Some(built) = found.as_ref().filter(|built| built.program == program) {
            return Ok(built.adapter.clone());
        }
        let path = self.locate(program.as_deref())?;
        let adapter = (self.build)(path);
        let replaced = found.replace(Built { program, adapter: adapter.clone() });
        if let (Some(old), Ok(mut retired)) = (replaced, self.retired.lock()) {
            retired.push(old.adapter);
        }
        Ok(adapter)
    }

    /// A full path is used as it is, once it is a file; a name is looked up in PATH.
    fn locate(&self, program: Option<&str>) -> Result<PathBuf, AgentError> {
        match program {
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
        let mut adapters = self
            .retired
            .lock()
            .map(|mut retired| std::mem::take(&mut *retired))
            .unwrap_or_default();
        if let Some(built) = self
            .found
            .lock()
            .ok()
            .and_then(|found| found.as_ref().map(|built| built.adapter.clone()))
        {
            adapters.push(built);
        }
        for adapter in adapters {
            adapter.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An adapter that answers every call with an error, which is all these tests need.
    struct Fake;

    #[async_trait]
    impl Adapter for Fake {
        fn kind(&self) -> AgentKind {
            AgentKind::Claude
        }

        async fn probe(&self) -> Result<AgentInfo, AgentError> {
            Err(AgentError::NotInstalled("fake".into()))
        }

        async fn open(
            &self,
            _spec: SessionSpec,
            _events: mpsc::Sender<AdapterEvent>,
        ) -> Result<Box<dyn Session>, AgentError> {
            Err(AgentError::NotInstalled("fake".into()))
        }

        async fn usage(&self) -> Result<UsageReport, AgentError> {
            Err(AgentError::NotInstalled("fake".into()))
        }

        async fn shutdown(&self) {}
    }

    /// A changed program is used by the next use of the agent: a new adapter is built from it, and
    /// the one built before is kept, not dropped, because a session may still run on it.
    #[tokio::test]
    async fn a_changed_program_builds_the_next_adapter_and_keeps_the_old_one() {
        // The test's own files: the source tree is edited while tests run, and a file in it can be
        // missing for a moment, which `locate` would report as not installed.
        let folder = tempfile::tempdir().unwrap();
        let first = folder.path().join("first-agent");
        let second = folder.path().join("second-agent");
        std::fs::write(&first, b"").unwrap();
        std::fs::write(&second, b"").unwrap();
        let built = Arc::new(Mutex::new(Vec::new()));
        let seen = built.clone();
        let slot: ProgramSlot = Arc::new(Mutex::new(Some(first.display().to_string())));
        let adapter = Installed::adapter(AgentKind::Claude, "claude", slot.clone(), move |path| {
            seen.lock().unwrap().push(path);
            Arc::new(Fake)
        });
        let _ = adapter.usage().await;
        let _ = adapter.usage().await;
        assert_eq!(
            built.lock().unwrap().as_slice(),
            std::slice::from_ref(&first),
            "built once, then kept"
        );

        *slot.lock().unwrap() = Some(second.display().to_string());
        let _ = adapter.usage().await;
        assert_eq!(built.lock().unwrap().as_slice(), [first, second], "the new program is built");
    }
}
