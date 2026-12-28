//! Which computer, and which process id space, a backend runs in. One engine can serve several of
//! them (Docker Desktop serves Windows and WSL, `DOCKER_HOST` another machine). The sweep asks the
//! local system whether a backend id still runs, so it may only look at what was made where that
//! question means something.

/// The label that carries the identity, on every job container and job HOME volume.
const HOST_LABEL: &str = "yukioshi.host";

/// `yukioshi.host=<id>` for this place, the same at every start. `None` when the system does not
/// tell; nothing is swept then.
pub fn host_label() -> Option<String> {
    Some(format!("{HOST_LABEL}={:016x}", fnv1a(identity()?.as_bytes())))
}

/// The machine, and the process id namespace: WSL distributions and containers with the same
/// machine id each count process ids of their own.
#[cfg(target_os = "linux")]
fn identity() -> Option<String> {
    use std::fs;
    let machine = ["/etc/machine-id", "/var/lib/dbus/machine-id", "/proc/sys/kernel/hostname"]
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .map(|text| text.trim().to_owned())
        .find(|text| !text.is_empty())?;
    let space = fs::read_link("/proc/self/ns/pid").ok()?;
    Some(format!("linux {machine} {}", space.display()))
}

/// The hardware id. The host name is not used: macOS changes it with the network.
#[cfg(target_os = "macos")]
fn identity() -> Option<String> {
    let mut id = [0u8; 16];
    let wait = libc::timespec { tv_sec: 5, tv_nsec: 0 };
    // SAFETY: the buffer holds the 16 bytes of a UUID, and the time limit lives across the call.
    let got = unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) };
    (got == 0).then(|| format!("macos {:032x}", u128::from_be_bytes(id)))
}

#[cfg(windows)]
fn identity() -> Option<String> {
    let name = std::env::var("COMPUTERNAME").ok().filter(|name| !name.is_empty())?;
    Some(format!("windows {name}"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn identity() -> Option<String> {
    None
}

/// A fixed hash, so that the label stays the same across builds and does not publish the machine
/// id to everyone who can list the engine's containers.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_is_the_same_at_every_call_and_shows_no_machine_id() {
        let label = host_label().expect("this system tells where it is");
        assert_eq!(Some(&label), host_label().as_ref());
        let id = label.strip_prefix("yukioshi.host=").expect("our label");
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn the_hash_is_the_published_fnv_1a() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
