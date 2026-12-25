//! What differs between systems: process groups and marks on Unix, a job object on Windows.

use std::time::Duration;

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
compile_error!("the supervisor runs on Linux, macOS and Windows only");

#[cfg(unix)]
mod unix;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{
    Group, Handle, any_member, attach_extra_pipe, configure, end_marked, exit_info, exited,
};

#[cfg(windows)]
pub(crate) use windows::{
    Group, Handle, any_member, attach_extra_pipe, configure, end_marked, exit_info, exited,
};

/// How long the processes of a child that has exited may run on before they are ended.
pub(crate) const TREE_GRACE: Duration = Duration::from_millis(500);
