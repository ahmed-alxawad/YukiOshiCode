//! Finds the containers a dead backend left behind. Each container name carries the id of the
//! backend that started it, so a later start can tell whose leftovers they are.

use crate::commands::NAME_PREFIX;

/// The backend id in a container name, when the name is one of ours.
pub fn backend_of(name: &str) -> Option<u32> {
    name.strip_prefix(NAME_PREFIX)?.split('-').next()?.parse().ok()
}

/// The names of the containers to remove: ours, of a backend other than this one, that is not
/// running any more.
pub fn leftovers(names: &[String], own_backend: u32, alive: impl Fn(u32) -> bool) -> Vec<String> {
    names
        .iter()
        .filter(|name| matches!(backend_of(name), Some(backend) if backend != own_backend && !alive(backend)))
        .cloned()
        .collect()
}

/// The container names printed by `ps`, one per line, keeping only those with our prefix.
pub fn parse_names(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|name| name.starts_with(NAME_PREFIX))
        .map(str::to_owned)
        .collect()
}

/// Whether a process id is running. When the system does not say, the answer is "yes", so that no
/// container is removed when its backend is not known to be dead.
#[cfg(unix)]
pub fn pid_alive(pid: u32) -> bool {
    // Zero and negative ids name process groups, never a backend.
    let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0) else {
        return false;
    };
    // SAFETY: signal 0 sends nothing, it only asks whether the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Whether a process id is running. When the system does not say, the answer is "yes", so that no
/// container is removed when its backend is not known to be dead.
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: the handle is not inherited and is only used to ask whether the process ended.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        // Windows answers "invalid parameter" for an id that no process has.
        let code = std::io::Error::last_os_error().raw_os_error();
        return code != Some(ERROR_INVALID_PARAMETER as i32);
    }
    // SAFETY: the handle is new and open, and nothing else owns it.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: the handle is open; a zero wait returns at once.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) != WAIT_OBJECT_0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_id_is_read_from_our_names_only() {
        assert_eq!(backend_of("yukioshi-agent-42-7-1"), Some(42));
        assert_eq!(backend_of("someone-42-7"), None);
        assert_eq!(backend_of("yukioshi-agent-x-1"), None);
    }

    #[test]
    fn only_dead_other_backends_are_leftovers() {
        let names: Vec<String> =
            ["yukioshi-agent-1-1-1", "yukioshi-agent-2-1-1", "yukioshi-agent-3-1-1", "other-4-1"]
                .map(str::to_owned)
                .to_vec();
        let alive = |pid: u32| pid == 2;
        assert_eq!(leftovers(&names, 1, alive), ["yukioshi-agent-3-1-1"]);
    }

    #[test]
    fn listing_keeps_only_our_names() {
        let text = "yukioshi-agent-5-1-9\n\nredis-cache\n  yukioshi-agent-6-2-0 \n";
        assert_eq!(parse_names(text), ["yukioshi-agent-5-1-9", "yukioshi-agent-6-2-0"]);
    }

    #[test]
    fn own_process_is_alive() {
        assert!(pid_alive(std::process::id()));
    }

    #[test]
    fn an_ended_process_is_not_alive() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        drop(child);
        assert!(!pid_alive(pid));
    }

    #[test]
    fn ids_that_name_no_process_are_not_alive() {
        #[cfg(unix)]
        assert!(!pid_alive(0));
        assert!(!pid_alive(u32::MAX));
    }
}
