// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/sweep.rs (`processes`) at commit b7a5ad18f4c9.
// Changed: only processes whose environment holds the exact mark are reported.
// The environment itself is read by the shared reader in the protocol crate.

use yukioshi_agent_protocol::AGENT_MARK_ENV;
use yukioshi_agent_protocol::macos_env::environment;

use super::unix::Marked;

/// Processes whose environment holds exactly `AGENT_MARK_ENV=token` for one of `tokens`, each with
/// its start time. Processes that cannot be read (other users, or gone already) do not count.
pub(super) fn marked_pids(tokens: &[&str]) -> Vec<Marked> {
    let needles = needles(tokens);
    all_pids()
        .into_iter()
        .filter_map(|pid| {
            let env = environment(pid)?;
            if !has_needle(&env, &needles) {
                return None;
            }
            Some(Marked { pid, started: started_at(pid)? })
        })
        .collect()
}

/// Whether the process still carries one of `tokens` in its environment.
pub(super) fn carries_mark(pid: i32, tokens: &[&str]) -> bool {
    let needles = needles(tokens);
    environment(pid).is_some_and(|env| has_needle(&env, &needles))
}

fn needles(tokens: &[&str]) -> Vec<Vec<u8>> {
    tokens.iter().map(|token| format!("{AGENT_MARK_ENV}={token}").into_bytes()).collect()
}

fn has_needle(env: &[u8], needles: &[Vec<u8>]) -> bool {
    env.split(|byte| *byte == 0).any(|var| needles.iter().any(|needle| var == needle.as_slice()))
}

fn all_pids() -> Vec<i32> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut pids = vec![0i32; count.max(0) as usize + 64];
    let size = (pids.len() * std::mem::size_of::<i32>()) as libc::c_int;
    let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(got.max(0) as usize);
    pids.retain(|&pid| pid > 0);
    pids
}

/// The start time in microseconds since the epoch; a reused process id gets a new one.
pub(super) fn started_at(pid: i32) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is a proc_bsdinfo, and its size is passed with it.
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if got != size {
        return None;
    }
    Some(info.pbi_start_tvsec.saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec))
}

/// Without pidfd on macOS, the process is checked just before the signal. The window that remains
/// is the time between that check and `kill`: a process that ends and whose id is reused in it
/// would get the signal. The check keeps that to the rare case of an id reused in microseconds.
pub(super) struct Held {
    pid: i32,
}

impl Held {
    pub(super) fn open(pid: i32) -> Option<Held> {
        Some(Held { pid })
    }

    pub(super) fn send(&self, signal: i32) {
        // SAFETY: kill takes a plain pid and signal; a gone process makes it fail, which is fine.
        unsafe {
            libc::kill(self.pid, signal);
        }
    }
}
