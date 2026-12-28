//! Owner-only file rights for the database file and its SQLite sidecars.

use std::fs::OpenOptions;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// The sidecars SQLite creates next to a WAL-mode database.
const SIDECARS: [&str; 2] = ["-wal", "-shm"];

/// Creates the database file if it is missing, then makes it and any existing sidecars owner-only.
///
/// SQLite creates new sidecars with the database's mode but does not tighten existing ones, so the sidecars are
/// restricted again after the database is opened. On Windows the user profile's ACLs apply and nothing is done.
pub fn restrict_to_owner(database: &Path) -> io::Result<()> {
    if !database.exists() {
        create_owner_only(database)?;
    }
    set_owner_only(database)?;
    for sidecar in sidecars(database) {
        match set_owner_only(&sidecar) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            other => other?,
        }
    }
    Ok(())
}

/// Restricts the sidecars that exist once the database is open in WAL mode.
pub fn restrict_sidecars(database: &Path) -> io::Result<()> {
    for sidecar in sidecars(database) {
        match set_owner_only(&sidecar) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            other => other?,
        }
    }
    Ok(())
}

fn sidecars(database: &Path) -> Vec<PathBuf> {
    SIDECARS
        .iter()
        .map(|suffix| {
            let mut name = database.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        })
        .collect()
}

#[cfg(unix)]
fn create_owner_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().append(true).create(true).mode(0o600).open(path).map(|_| ())
}

#[cfg(not(unix))]
fn create_owner_only(path: &Path) -> io::Result<()> {
    OpenOptions::new().append(true).create(true).open(path).map(|_| ())
}

#[cfg(unix)]
fn set_owner_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_owner_only(path: &Path) -> io::Result<()> {
    let _ = path;
    Ok(())
}
