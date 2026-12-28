//! Unix implementation: holder processes on Unix sockets, pseudo-terminals from `openpty`.

pub mod ipc;
pub mod pty;

use std::{fs::File, io::Read};

/// Fills `bytes` with random data from the kernel.
pub fn fill_random(bytes: &mut [u8]) -> std::io::Result<()> {
    File::open("/dev/urandom")?.read_exact(bytes)
}
