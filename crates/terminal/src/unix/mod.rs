//! Unix implementation: holder processes on Unix sockets, pseudo-terminals from `openpty`.

mod client;
mod holder;
mod pty;
mod socket;

pub use client::{AttachInput, AttachOutput, Attachment, attach, close, list, open, resize};
pub use holder::run_holder;
