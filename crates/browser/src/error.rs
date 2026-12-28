//! The errors of the browser crate. Their messages are shown to the model, so they say what to do.

use std::io;

use thiserror::Error;
use yukioshi_agent_protocol::AgentError;

use crate::actions::ActionError;
use crate::cdp::CdpError;
use crate::launch::LaunchError;
use crate::outline::OutlineError;
use crate::policy::PolicyError;

#[derive(Debug, Error)]
pub enum BrowserError {
    #[error(transparent)]
    Launch(#[from] LaunchError),
    #[error("the browser could not be started: {0}")]
    Start(#[from] AgentError),
    #[error(transparent)]
    Cdp(#[from] CdpError),
    #[error(transparent)]
    Action(#[from] ActionError),
    #[error(transparent)]
    Outline(#[from] OutlineError),
    #[error(transparent)]
    Policy(#[from] PolicyError),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("the browser answered in a form that was not expected: {0}")]
    Protocol(String),
    #[error("a request could not be encoded: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("the screenshot could not be decoded: {0}")]
    Image(#[from] base64::DecodeError),
    #[error("no tab number {0}; list the tabs to see the open ones")]
    NoTab(u32),
}
