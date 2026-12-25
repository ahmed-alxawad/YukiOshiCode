// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/sweep.rs (`processes`, `environ`, `members`) at commit
// b7a5ad18f4c9. Changed: only processes whose environment holds the exact mark
// are returned; the parent walk is dropped, because a process without the mark
// is never ended. The parent-death signal is new.

use std::io;

use tokio::process::Command;

use yukioshi_agent_protocol::AGENT_MARK_ENV;

/// Processes whose environment holds exactly `AGENT_MARK_ENV=token` for one of `tokens`.
/// Processes that cannot be read (other users, or gone already) do not count.
pub(super) fn marked_pids(tokens: &[&str]) -> Vec<i32> {
    let needles: Vec<Vec<u8>> =
        tokens.iter().map(|token| format!("{AGENT_MARK_ENV}={token}").into_bytes()).collect();
    // /proc is always there on Linux; without it there is nothing to scan.
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| {
            environ(pid).is_some_and(|env| {
                env.split(|byte| *byte == 0)
                    .any(|var| needles.iter().any(|needle| var == needle.as_slice()))
            })
        })
        .collect()
}

/// NUL-separated `KEY=value` entries.
fn environ(pid: i32) -> Option<Vec<u8>> {
    std::fs::read(format!("/proc/{pid}/environ")).ok().filter(|env| !env.is_empty())
}

/// Asks the kernel to end the child when the backend dies. The signal follows the
/// thread that started the child, so it fires when that thread ends. The parent
/// check covers a backend that died before the call ran.
pub(super) fn die_with_parent(cmd: &mut Command) {
    let backend = std::process::id() as libc::pid_t;
    // SAFETY: the closure runs between fork and exec and makes only system calls.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != backend {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}
