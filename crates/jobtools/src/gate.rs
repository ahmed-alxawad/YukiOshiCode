//! The backend's side of one job's endpoint. Each job gets its own endpoint, so a job's MCP
//! server reaches the backend and nothing else: no other job, and not the backend's main socket.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use yukioshi_agent_protocol::{Handler, JobId, Peer, Reply, RpcError};

use crate::tools::{JobTools, Jobs};

pub struct Gate<J: Jobs> {
    tools: Arc<JobTools<J>>,
    /// The job this endpoint belongs to. Its secret is the only one that the endpoint accepts.
    job: JobId,
}

impl<J: Jobs> Gate<J> {
    pub fn new(tools: Arc<JobTools<J>>, job: JobId) -> Self {
        Self { tools, job }
    }
}

#[async_trait]
impl<J: Jobs + 'static> Handler for Gate<J> {
    async fn call(&self, _peer: &Peer, method: &str, params: Value) -> Result<Reply, RpcError> {
        let secret = params.get("secret").and_then(Value::as_str).unwrap_or_default();
        match method {
            "jobtools.check" if self.tools.is_live_at(&self.job, secret) => {
                Ok(Reply::Value(json!({"live": true})))
            }
            "jobtools.check" => Ok(Reply::Value(json!({"live": false}))),
            "jobtools.call" => {
                let tool = params.get("tool").and_then(Value::as_str).unwrap_or_default();
                let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
                match self.tools.call_at(&self.job, secret, tool, &args).await {
                    Ok(text) => Ok(Reply::Value(json!({"text": text}))),
                    Err(message) => Err(RpcError::new(RpcError::NOT_ALLOWED, message)),
                }
            }
            other => Err(RpcError::new(
                RpcError::METHOD_NOT_FOUND,
                format!("no method '{other}' on a job endpoint"),
            )),
        }
    }
}

/// Starts the endpoint of one job at `path`. The caller keeps the server and stops it when the job
/// ends, which also ends the endpoint for every later call.
pub async fn open<J: Jobs + 'static>(
    path: std::path::PathBuf,
    tools: Arc<JobTools<J>>,
    job: JobId,
) -> Result<yukioshi_agent_transport::Server, yukioshi_agent_transport::TransportError> {
    yukioshi_agent_transport::serve(
        yukioshi_agent_transport::Endpoint::Job(path),
        Arc::new(Gate::new(tools, job)),
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{
        guard::Limits,
        tools::{ChildSpec, View},
    };

    /// A job family whose backend calls all fail: this test asks only what the endpoint answers.
    struct NoJobs;

    #[async_trait]
    impl Jobs for NoJobs {
        async fn start(&self, _child: &ChildSpec) -> Result<View, String> {
            Err("no jobs in this test".into())
        }

        async fn send(&self, _job: &JobId, _message: &str) -> Result<(), String> {
            Err("no jobs in this test".into())
        }

        async fn wait(&self, _jobs: &[JobId], _timeout: Duration) -> Result<Vec<View>, String> {
            Err("no jobs in this test".into())
        }

        async fn view(&self, _job: &JobId) -> Result<View, String> {
            Err("no jobs in this test".into())
        }

        async fn stop(&self, _job: &JobId) -> Result<(), String> {
            Err("no jobs in this test".into())
        }
    }

    /// A job's endpoint answers the job tools only. The backend's own methods, such as the change of
    /// the safety settings, are not on it, whatever the caller sends.
    #[tokio::test]
    async fn a_job_endpoint_does_not_answer_the_settings_methods() {
        let tools = Arc::new(JobTools::new(NoJobs, Limits::default()));
        let gate = Gate::new(tools, "job-1".to_owned());
        let params = json!({"secret": "anything", "protocol_version": 1, "agent_sandbox": "off"});
        let refused = match gate.call(&Peer::default(), "settings.apply", params).await {
            Err(error) => error,
            Ok(_) => panic!("a job endpoint changed the settings"),
        };
        assert_eq!(refused.code, RpcError::METHOD_NOT_FOUND);
    }
}
