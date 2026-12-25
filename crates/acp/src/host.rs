//! Starts the agent's one process when it is needed, and starts it again after it has ended.

use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use serde_json::json;
use tokio::sync::Mutex;
use yukioshi_agent_protocol::{AgentError, ModelInfo, ProcessSpec, Spawner};

use crate::{
    launch::Launch,
    rpc::{Process, to_agent_error},
    wire,
};

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(60);
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(2);

pub(crate) struct Host {
    launch: Launch,
    spawner: Arc<dyn Spawner>,
    process: Mutex<Option<Arc<Process>>>,
}

impl Host {
    pub(crate) fn new(launch: Launch, spawner: Arc<dyn Spawner>) -> Self {
        Self { launch, spawner, process: Mutex::new(None) }
    }

    pub(crate) fn spawner(&self) -> Arc<dyn Spawner> {
        self.spawner.clone()
    }

    /// The mode that makes the program ask before it acts. None when the program does not ask.
    pub(crate) fn ask_mode(&self) -> Option<&'static str> {
        self.launch.ask_mode.filter(|_| self.launch.asks_before_actions)
    }

    /// The live process. A new one is started and initialised when there is none.
    pub(crate) async fn process(&self, cwd: &Path) -> Result<Arc<Process>, AgentError> {
        let mut slot = self.process.lock().await;
        if let Some(process) = slot.as_ref().filter(|process| process.is_alive()) {
            return Ok(process.clone());
        }
        *slot = None;
        let process = Arc::new(self.start(cwd).await?);
        *slot = Some(process.clone());
        Ok(process)
    }

    /// The models the agent listed the last time it reported them. Empty before any session.
    pub(crate) async fn models(&self) -> Vec<ModelInfo> {
        self.process.lock().await.as_ref().map(|process| process.models()).unwrap_or_default()
    }

    pub(crate) async fn shutdown(&self) {
        let process = self.process.lock().await.take();
        if let Some(process) = process {
            process.stop(STOP_GRACE).await;
        }
    }

    async fn start(&self, cwd: &Path) -> Result<Process, AgentError> {
        let spec = ProcessSpec {
            program: self.launch.program.clone(),
            args: self.launch.args.clone(),
            cwd: cwd.to_path_buf(),
            env_set: BTreeMap::new(),
            env_remove: self.launch.env_remove.clone(),
        };
        let io = self.spawner.spawn(spec).await?;
        let mut process = Process::start(io);
        let answer = process.call("initialize", initialize_params(), Some(HANDSHAKE_LIMIT)).await;
        let caps = answer
            .map_err(|err| to_agent_error(err, "the handshake"))
            .and_then(|result| wire::caps_from_initialize(&result).map_err(AgentError::Protocol));
        match caps {
            Ok(caps) => {
                process.caps = caps;
                Ok(process)
            }
            Err(err) => {
                process.stop(STOP_GRACE).await;
                Err(err)
            }
        }
    }
}

/// The client capabilities the backend offers. Reading files is offered; writing is not, because
/// each edit already asks for permission; terminals are not offered at all.
fn initialize_params() -> serde_json::Value {
    json!({
        "protocolVersion": wire::PROTOCOL_VERSION,
        "clientCapabilities": {
            "fs": { "readTextFile": true, "writeTextFile": false },
            "terminal": false
        },
        "clientInfo": { "name": "yukioshi", "version": env!("CARGO_PKG_VERSION") }
    })
}
