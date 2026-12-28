//! What differs between systems: process groups and marks on Unix, a job object on Windows.

use std::ffi::OsString;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::child::ChildPipe;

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
    Group, Handle, Process, any_member, close_inherited, end_marked, end_tree, exit_info, exited,
    reap, spawn,
};

#[cfg(target_os = "linux")]
pub(crate) use linux::started_at;
#[cfg(target_os = "macos")]
pub(crate) use macos::started_at;

#[cfg(windows)]
pub(crate) use windows::{
    Group, Handle, Process, any_member, end_marked, exit_info, exited, reap, spawn,
};

/// How long the processes of a child that has exited may run on before they are ended.
pub(crate) const TREE_GRACE: Duration = Duration::from_millis(500);

/// Placeholders in the arguments and environment values of a spawn with an extra pipe. They are
/// replaced by the child's ends of the pipe: fd numbers on Unix, handle values on Windows.
pub const PIPE_READ_PLACEHOLDER: &str = "{child-read}";
pub const PIPE_WRITE_PLACEHOLDER: &str = "{child-write}";

/// A started child, before the supervisor takes over. `child` and `group` are handed to `supervise`.
pub(crate) struct Spawned {
    pub(crate) child: Process,
    pub(crate) group: Group,
    pub(crate) pid: Option<u32>,
    pub(crate) stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub(crate) stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub(crate) stderr: Box<dyn AsyncRead + Send + Unpin>,
    pub(crate) extra: Option<ChildPipe>,
}

/// Replaces the pipe placeholders in the arguments and the environment values of `spec`.
pub(crate) fn fill_pipe_names(
    spec: &yukioshi_agent_protocol::ProcessSpec,
    read: &str,
    write: &str,
) -> yukioshi_agent_protocol::ProcessSpec {
    let fill = |text: &str| {
        text.replace(PIPE_READ_PLACEHOLDER, read).replace(PIPE_WRITE_PLACEHOLDER, write)
    };
    let mut filled = spec.clone();
    // An argument that is not UTF-8 holds no placeholder, so it is kept as it is.
    filled.args = spec
        .args
        .iter()
        .map(|arg| match arg.to_str() {
            Some(text) => OsString::from(fill(text)),
            None => arg.clone(),
        })
        .collect();
    filled.env_set = spec.env_set.iter().map(|(k, v)| (k.clone(), fill(v))).collect();
    filled
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use yukioshi_agent_protocol::ProcessSpec;

    use super::*;

    #[test]
    fn the_placeholders_are_filled_in_arguments_and_environment_values_only() {
        let spec = ProcessSpec {
            program: "/bin/true".into(),
            args: vec!["--io={child-read},{child-write}".into(), "{child-read}".into()],
            cwd: "/".into(),
            env_set: BTreeMap::from([("PIPES".to_owned(), "{child-write}".to_owned())]),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        };
        let filled = fill_pipe_names(&spec, "11", "12");
        assert_eq!(filled.args, vec![OsString::from("--io=11,12"), OsString::from("11")]);
        assert_eq!(filled.env_set["PIPES"], "12");
        assert_eq!(filled.program, spec.program);
    }
}
