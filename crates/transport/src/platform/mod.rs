//! The parts of the transport that depend on the operating system. Each system has its own file,
//! and the rest of the crate sees only the names exported here.

#[cfg(unix)]
pub(crate) mod unix;
#[cfg(windows)]
pub(crate) mod windows;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod other;
#[cfg(windows)]
mod windows_process;

#[cfg(target_os = "linux")]
pub(crate) use linux::{MARKS_READABLE, Status, environ_has, status};
#[cfg(target_os = "macos")]
pub(crate) use macos::{MARKS_READABLE, Status, environ_has, status};
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) use other::{MARKS_READABLE, Status, environ_has, status};
#[cfg(windows)]
pub(crate) use windows_process::{MARKS_READABLE, Status, environ_has, status};
