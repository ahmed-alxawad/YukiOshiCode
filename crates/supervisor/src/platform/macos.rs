// Adapted from herdr-core (https://github.com/ogulcancelik/herdr, Apache-2.0),
// crates/herdr-core/src/foreground.rs (`procargs`) and
// crates/herdr-core/src/sweep.rs (`processes`, `environ`) at commit b7a5ad18f4c9.
// Changed: returns only the environment, and only processes whose environment
// holds the exact mark are reported. Not run on macOS yet.

use yukioshi_agent_protocol::AGENT_MARK_ENV;

/// Processes whose environment holds exactly `AGENT_MARK_ENV=token`.
pub(super) fn marked_pids(token: &str) -> Vec<i32> {
    let needle = format!("{AGENT_MARK_ENV}={token}").into_bytes();
    all_pids()
        .into_iter()
        .filter(|&pid| {
            environment(pid)
                .is_some_and(|env| env.split(|byte| *byte == 0).any(|var| var == needle.as_slice()))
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

/// KERN_PROCARGS2: argc, the executable path, the arguments, then the environment,
/// each NUL-terminated. Processes of other users cannot be read and do not count.
fn environment(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    let call = |buf: *mut libc::c_void, size: &mut libc::size_t, mib: &mut [i32; 3]| unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, buf, size, std::ptr::null_mut(), 0)
    };
    if call(std::ptr::null_mut(), &mut size, &mut mib) != 0 || size < 4 {
        return None;
    }
    let mut buf = vec![0u8; size];
    if call(buf.as_mut_ptr().cast(), &mut size, &mut mib) != 0 {
        return None;
    }
    buf.truncate(size);
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?) as usize;
    let mut rest = &buf[4..];
    let end_of = |bytes: &[u8]| bytes.iter().position(|byte| *byte == 0);
    rest = &rest[end_of(rest)? + 1..];
    while rest.first() == Some(&0) {
        rest = &rest[1..];
    }
    for _ in 0..argc {
        rest = &rest[end_of(rest)? + 1..];
    }
    Some(rest.to_vec())
}
