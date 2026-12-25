//! The parts of the transport that depend on the operating system. Each system has its own file,
//! and the rest of the crate sees only the names exported here.

#[cfg(unix)]
pub(crate) mod unix;
#[cfg(windows)]
pub(crate) mod windows;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod other;

#[cfg(target_os = "linux")]
pub(crate) use linux::{Status, environ_has, status};
#[cfg(not(target_os = "linux"))]
pub(crate) use other::{Status, environ_has, status};
