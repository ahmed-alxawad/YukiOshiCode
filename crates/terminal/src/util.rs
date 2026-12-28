//! Helpers that do not depend on the operating system.

use std::{fs, io, path::Path};

use crate::platform;

/// A random id, 16 lower-case hex digits. It is also the name of the terminal's socket file, so it is
/// short: a socket path may have 104 bytes on macOS, and the home folder takes its part of them.
pub fn new_id() -> io::Result<String> {
    let mut bytes = [0u8; 8];
    platform::fill_random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn is_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
