//! The service registration file: the same JSON and rights as the TypeScript CLI writes, so the client finds the
//! server. It is written to a temporary file first and renamed over the old one, and it is removed on shutdown only
//! while it still names this process.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The registration record. Field order matches the TypeScript writer. Its Debug output hides the password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub id: String,
    pub version: String,
    pub url: String,
    pub pid: u32,
    pub password: String,
}

/// A random ID of 128 bits as 32 hex characters, so two servers never share a registration.
pub fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl std::fmt::Debug for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registration")
            .field("id", &self.id)
            .field("version", &self.version)
            .field("url", &self.url)
            .field("pid", &self.pid)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// Writes the record atomically. The file is created with mode 0600 on Unix, so it is never readable by others, not
/// even for an instant.
pub fn write(path: &Path, record: &Registration) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string(record).map_err(io::Error::other)?;
    let temp = temp_path(path, &record.id);
    let result = write_temp(&temp, text.as_bytes()).and_then(|()| rename_with_retries(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn temp_path(path: &Path, id: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{id}.tmp"));
    PathBuf::from(name)
}

fn write_temp(temp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = create_private(temp)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // The mode is set at creation. The umask can only remove bits from it, never add any.
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<fs::File> {
    // Windows has no mode bits. The file keeps the ACL of its folder, which is the user's state folder.
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// Windows can refuse a rename while a reader has the file open, so the rename is retried briefly, as the TypeScript
/// writer does.
fn rename_with_retries(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(_) if attempts < 20 => {
                attempts += 1;
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Removes the file only if it still holds this record. A file written by another server is left alone.
pub fn remove_if_owned(path: &Path, record: &Registration) -> io::Result<bool> {
    let Ok(text) = fs::read_to_string(path) else {
        return Ok(false);
    };
    let Ok(found) = serde_json::from_str::<Registration>(&text) else {
        return Ok(false);
    };
    if found != *record {
        return Ok(false);
    }
    fs::remove_file(path).map(|()| true)
}

/// Reads a registration file, for tests and for a client that wants to check ownership.
pub fn read(path: &Path) -> io::Result<Registration> {
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(io::Error::other)
}
