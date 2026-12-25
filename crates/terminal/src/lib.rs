//! Terminals that outlive the backend that opened them.
//!
//! Each terminal runs in its own holder process. The holder owns the pseudo-terminal, keeps the
//! last megabyte of output, and serves any number of attached clients. A backend that ends or is
//! replaced finds its terminals again by listing the holder folder.
//!
//! See README.md for the design and what is not done yet.

mod error;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub use error::{Result, TerminalError};
use serde::{Deserialize, Serialize};

/// The first argument that makes the holder program run `run_holder`.
pub const HOLDER_ARG: &str = "terminal-holder";

/// Bytes of output kept for a new attachment.
pub const TAIL_BYTES: usize = 1 << 20;

/// A terminal's name: a random hex string that is also its socket name.
pub type TerminalId = String;

/// Where the holder sockets live, and which program runs a holder.
#[derive(Debug, Clone)]
pub struct Holder {
    dir: PathBuf,
    program: PathBuf,
}

impl Holder {
    /// `dir` must be absolute; it is created with mode 0700 when missing. `program` must be the
    /// holder binary (`yukioshi-terminal-holder`), absolute.
    pub fn new(dir: impl Into<PathBuf>, program: impl Into<PathBuf>) -> Result<Self> {
        let (dir, program) = (dir.into(), program.into());
        if !dir.is_absolute() || !program.is_absolute() {
            return Err(TerminalError::Invalid(
                "the holder folder and program must be absolute paths".into(),
            ));
        }
        Ok(Self { dir, program })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

/// How a program ended. Both fields are empty while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// What to start, mirroring `ProcessSpec` in the protocol crate. The environment is the caller's
/// own, with `env_set` added and `env_remove` taken away.
#[derive(Debug, Clone)]
pub struct OpenSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env_set: BTreeMap<String, String>,
    pub env_remove: Vec<String>,
    pub size: Size,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    pub id: TerminalId,
    pub pid: u32,
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub size: Size,
    pub exit: Option<Exit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachOptions {
    pub size: Size,
    /// `true` lets this attachment type; a second typist takes over from the first.
    pub control: bool,
}

/// An open attachment. Split it to read and write from different threads.
pub struct Attachment {
    _private: (),
}

impl Attachment {
    /// Bytes at the start of the output that replay the kept tail. Terminal replies to queries in
    /// them must not be sent back to the program.
    pub fn replay_len(&self) -> u64 {
        0
    }

    /// Whether this attachment may type.
    pub fn controls(&self) -> bool {
        false
    }

    pub fn split(self) -> Result<(AttachOutput, AttachInput)> {
        let _ = self;
        Err(TerminalError::Unsupported("split is not written yet"))
    }
}

pub struct AttachOutput {
    _private: (),
}

pub struct AttachInput {
    _private: (),
}

impl AttachInput {
    /// Sends typed bytes to the program. Fails with `ReadOnly` for a watcher.
    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        let _ = bytes;
        Err(TerminalError::Unsupported("send is not written yet"))
    }
}

/// One thing the program or the holder says to an attached client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Data(Vec<u8>),
    /// This many bytes were lost, because the client read too slowly to keep up.
    Lost(u64),
    Exited(Exit),
}

/// Starts a terminal. Starts its holder when needed. Returns once the program is running, or
/// with the reason it could not start.
pub fn open(holder: &Holder, spec: &OpenSpec) -> Result<TerminalInfo> {
    let _ = (holder, spec);
    Err(TerminalError::Unsupported("open is not written yet"))
}

/// Every terminal whose holder still answers, with its state.
pub fn list(holder: &Holder) -> Result<Vec<TerminalInfo>> {
    let _ = holder;
    Err(TerminalError::Unsupported("list is not written yet"))
}

pub fn resize(holder: &Holder, id: &str, size: Size) -> Result<()> {
    let _ = (holder, id, size);
    Err(TerminalError::Unsupported("resize is not written yet"))
}

/// Ends the program (hang-up, then kill after a grace period), and removes the terminal once its
/// exit is known.
pub fn close(holder: &Holder, id: &str) -> Result<()> {
    let _ = (holder, id);
    Err(TerminalError::Unsupported("close is not written yet"))
}

pub fn attach(holder: &Holder, id: &str, options: AttachOptions) -> Result<Attachment> {
    let _ = (holder, id, options);
    Err(TerminalError::Unsupported("attach is not written yet"))
}

/// Runs the holder of terminal `id` in `dir` until its program has ended and its exit has been
/// reported, or until it is closed. Blocks. Called by the holder binary.
pub fn run_holder(dir: &Path, id: &str) -> Result<()> {
    let _ = (dir, id);
    Err(TerminalError::Unsupported("run_holder is not written yet"))
}
