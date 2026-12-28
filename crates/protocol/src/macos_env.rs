// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/foreground.rs (`procargs`) and
// crates/herdr-core/src/sweep.rs (`environ`) at commit b7a5ad18f4c9.
// Changed: returns only the environment bytes, and is shared by the supervisor
// and the transport.

/// The environment of a process, as NUL-separated `KEY=value` entries.
///
/// KERN_PROCARGS2 gives argc, the executable path, the arguments, then the environment, each
/// NUL-terminated. For some system binaries (such as `/bin/sh` and `/bin/zsh`) the kernel leaves
/// the environment out. That is an empty result here, not an error: such a process has no mark
/// that can be seen, so the caller must rely on the group or job check.
///
/// `None` when the process is gone or its arguments cannot be read, such as another user's process.
pub fn environment(pid: i32) -> Option<Vec<u8>> {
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
