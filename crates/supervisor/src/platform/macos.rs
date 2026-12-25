// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/sweep.rs (`processes`) at commit b7a5ad18f4c9.
// Changed: only processes whose environment holds the exact mark are reported.
// The environment itself is read by the shared reader in the protocol crate.

use yukioshi_agent_protocol::AGENT_MARK_ENV;
use yukioshi_agent_protocol::macos_env::environment;

/// Processes whose environment holds exactly `AGENT_MARK_ENV=token`.
pub(super) fn marked_pids(tokens: &[&str]) -> Vec<i32> {
    let needles: Vec<Vec<u8>> =
        tokens.iter().map(|token| format!("{AGENT_MARK_ENV}={token}").into_bytes()).collect();
    all_pids()
        .into_iter()
        .filter(|&pid| {
            environment(pid).is_some_and(|env| {
                env.split(|byte| *byte == 0)
                    .any(|var| needles.iter().any(|needle| var == needle.as_slice()))
            })
        })
        .collect()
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
