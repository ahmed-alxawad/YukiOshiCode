//! Windows: the folder sits in the user's data folder, whose access rules already keep it to the
//! user. Folders cannot be synced, so that step does nothing. Not verified on Windows yet.

use std::{
    fs::{self, OpenOptions},
    io,
    path::Path,
};

pub fn private_options() -> OpenOptions {
    OpenOptions::new()
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

pub fn restrict_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

pub fn sync_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}
