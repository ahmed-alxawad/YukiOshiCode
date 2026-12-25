//! Job ids become folder names, so only a small set of names is allowed.

use std::io;

const MAX_LEN: usize = 96;

/// Names Windows reserves for devices, which cannot be folder names on any system.
const DEVICE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Lowercase only: names that differ in case would share one folder on macOS and Windows.
pub fn check(id: &str) -> io::Result<()> {
    let allowed = !id.is_empty()
        && id.len() <= MAX_LEN
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        });
    if allowed && !DEVICE_NAMES.contains(&id) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "job id {id:?} cannot be a folder name: use 1 to {MAX_LEN} lowercase letters, \
             digits, '-' or '_', and no Windows device name"
        ),
    ))
}
