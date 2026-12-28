//! Folders that a client names to be hidden from jobs. The list only grows.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

/// At most this many folders are kept.
const LIMIT: usize = 64;

#[derive(Debug, Clone, Default)]
pub struct HiddenFolders {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    folders: Vec<PathBuf>,
    file: Option<PathBuf>,
}

impl HiddenFolders {
    /// The list that is saved in `file`, with what it already holds.
    pub fn kept_in(file: PathBuf) -> Self {
        let folders = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { inner: Arc::new(Mutex::new(Inner { folders, file: Some(file) })) }
    }

    pub fn folders(&self) -> Vec<PathBuf> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).folders.clone()
    }

    /// Adds folders. All of them or none: each must be an absolute path.
    pub fn add(&self, more: &[PathBuf]) -> io::Result<()> {
        let refuse = |why: String| Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut folders = inner.folders.clone();
        for folder in more {
            if !folder.is_absolute() || folder.parent().is_none() {
                return refuse(format!("{} is not a folder that can be hidden", folder.display()));
            }
            if !folders.contains(folder) {
                folders.push(folder.clone());
            }
        }
        if folders.len() > LIMIT {
            return refuse(format!("more than {LIMIT} folders to hide"));
        }
        if folders != inner.folders {
            if let Some(file) = &inner.file {
                let bytes = serde_json::to_vec(&folders).map_err(io::Error::other)?;
                if let Some(parent) = file.parent() {
                    crate::profile::create_private(parent)?;
                }
                std::fs::write(file, bytes)?;
            }
            inner.folders = folders;
        }
        Ok(())
    }
}
