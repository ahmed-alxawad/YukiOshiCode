//! Terminals that outlive the backend that opened them.
//!
//! Each terminal runs in its own holder process. The holder owns the pseudo-terminal, keeps the
//! last megabyte of output, and serves any number of attached clients. A backend that ends or is
//! replaced finds its terminals again by listing the holder folder.
//!
//! The holder and the client logic are shared. `unix` and `windows` provide the same names: the
//! pseudo-terminal, the connection to a holder, and the folder rules.
//!
//! See README.md for the design and what is not done yet.

mod client;
mod error;
mod holder;
mod input;
mod protocol;
mod reader;
mod ring;
mod status;
#[cfg(unix)]
mod unix;
mod util;
#[cfg(windows)]
mod windows;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub use client::{AttachInput, AttachOutput, Attachment, Stopper};
pub use error::{Result, TerminalError};
pub use reader::{MAX_BYTES, MAX_LINES, ReadOptions, Reader, ScreenText, open_reader};
use serde::{Deserialize, Serialize};
pub use status::Status;
pub use yukioshi_agent_screen::Cursor;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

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
    /// `dir` must be absolute; it is created as a private folder when missing. `program` must be
    /// the holder binary (`yukioshi-terminal-holder`), absolute.
    pub fn new(dir: impl Into<PathBuf>, program: impl Into<PathBuf>) -> Result<Self> {
        let (dir, program) = (dir.into(), program.into());
        if !dir.is_absolute() || !program.is_absolute() {
            return Err(TerminalError::Invalid(
                "the holder folder and program must be absolute paths".into(),
            ));
        }
        Ok(Self { dir, program })
    }

    /// The file that names a terminal in the holder folder. On Unix it is the socket itself; on
    /// Windows it marks the terminal and the named pipe is derived from its name.
    fn socket_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.sock"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

/// How a program ended. Both fields are empty when the status could not be read.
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
    /// Keep the program running while no backend is connected (see `Spawn::keep_running`).
    pub keep_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    pub id: TerminalId,
    pub pid: u32,
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub size: Size,
    pub exit: Option<Exit>,
    /// The protocol version of a holder that runs another version. Such a terminal is listed so it
    /// is not forgotten, but its other fields are unknown and it cannot be used: end it first.
    pub outdated: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachOptions {
    pub size: Size,
    /// `true` lets this attachment type; a second typist takes over from the first.
    pub control: bool,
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
    client::open(holder, spec)
}

/// Every terminal whose holder still answers, with its state.
pub fn list(holder: &Holder) -> Result<Vec<TerminalInfo>> {
    client::list(holder)
}

pub fn resize(holder: &Holder, id: &str, size: Size) -> Result<()> {
    client::resize(holder, id, size)
}

/// Ends the program (hang-up, then kill after a grace period), and removes the terminal once its
/// exit is known. Afterwards the terminal is no longer listed.
pub fn close(holder: &Holder, id: &str) -> Result<()> {
    client::close(holder, id)
}

pub fn attach(holder: &Holder, id: &str, options: AttachOptions) -> Result<Attachment> {
    client::attach(holder, id, options)
}

/// Runs the holder of terminal `id` in `dir` until it is closed, or until it has ended and has
/// been left alone for a while. Blocks. Called by the holder binary.
pub fn run_holder(dir: &Path, id: &str) -> Result<()> {
    holder::run_holder(dir, id)
}
