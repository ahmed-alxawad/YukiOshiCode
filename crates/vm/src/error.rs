//! Why the agent VM cannot run a job. Each message tells the user the next step.

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum VmError {
    /// The user chose the VM, but it is not usable now. The caller asks the user; it must never
    /// run the job in another sandbox on its own.
    #[error(
        "the agent VM is turned on, but {why}. Ask the user: install it as the plan shows, or \
         turn the VM off to use the agent sandbox again. No job runs without the VM while it is on"
    )]
    Missing { why: String },
    /// YukiOshi never pulls an image by itself; the user runs the pull step of the plan.
    #[error("the image {image} is not on this computer. {pull}")]
    ImageMissing { image: String, pull: String },
    /// A setting that would weaken the VM. Refused before anything starts.
    #[error("refused: {0}")]
    Refused(String),
    /// The engine ran but failed in a way the user must read.
    #[error("the container engine failed: {0}")]
    Engine(String),
    #[error("cannot start the agent VM: {0}")]
    Io(#[from] io::Error),
}

/// What the supervisor sees when a job cannot start in the VM. The text keeps the next step.
impl From<VmError> for yukioshi_agent_protocol::AgentError {
    fn from(error: VmError) -> Self {
        yukioshi_agent_protocol::AgentError::Exited(error.to_string())
    }
}
