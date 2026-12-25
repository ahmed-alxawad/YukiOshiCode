//! Terminals on platforms without a holder yet. Windows needs ConPTY and a named pipe per holder;
//! until those exist, every call says so instead of failing somewhere deeper.

use std::path::Path;

use crate::{AttachOptions, Holder, OpenSpec, Output, Result, Size, TerminalError, TerminalInfo};

const WHY: &str = "pseudo-terminal holders are only written for Unix so far";

/// Never created on this platform, so its methods are never called.
pub enum Attachment {}

pub enum AttachOutput {}

pub enum AttachInput {}

impl Attachment {
    pub fn replay_len(&self) -> u64 {
        match *self {}
    }

    pub fn controls(&self) -> bool {
        match *self {}
    }

    pub fn split(self) -> Result<(AttachOutput, AttachInput)> {
        match self {}
    }
}

impl AttachOutput {
    pub fn next_output(&mut self) -> Result<Option<Output>> {
        match *self {}
    }
}

impl AttachInput {
    pub fn send(&mut self, _bytes: &[u8]) -> Result<()> {
        match *self {}
    }
}

pub fn open(_holder: &Holder, _spec: &OpenSpec) -> Result<TerminalInfo> {
    Err(TerminalError::Unsupported(WHY))
}

pub fn list(_holder: &Holder) -> Result<Vec<TerminalInfo>> {
    Err(TerminalError::Unsupported(WHY))
}

pub fn resize(_holder: &Holder, _id: &str, _size: Size) -> Result<()> {
    Err(TerminalError::Unsupported(WHY))
}

pub fn close(_holder: &Holder, _id: &str) -> Result<()> {
    Err(TerminalError::Unsupported(WHY))
}

pub fn attach(_holder: &Holder, _id: &str, _options: AttachOptions) -> Result<Attachment> {
    Err(TerminalError::Unsupported(WHY))
}

pub fn run_holder(_dir: &Path, _id: &str) -> Result<()> {
    Err(TerminalError::Unsupported(WHY))
}
