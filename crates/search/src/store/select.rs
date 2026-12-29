//! Which vector store the settings choose, and where the local index file of a LanceDB folder lives.
//!
//! `lancedb` (the name in older files), `local` and no setting at all all open the local store. `qdrant` keeps
//! the Qdrant server. The LanceDB folder itself is never written: the local file is a sibling named after it.

use std::path::{Path, PathBuf};

use super::local::{LocalOptions, LocalStore, open_local_store};
use crate::config::VectorStoreKind;
use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreChoice {
    Local,
    Qdrant,
}

pub fn choose_store(configured: Option<VectorStoreKind>) -> StoreChoice {
    match configured {
        None | Some(VectorStoreKind::Lancedb | VectorStoreKind::Local) => StoreChoice::Local,
        Some(VectorStoreKind::Qdrant) => StoreChoice::Qdrant,
    }
}

/// `<folder>.sqlite`, next to the LanceDB folder.
pub fn local_file_for(directory: &Path) -> PathBuf {
    let mut name = directory.as_os_str().to_os_string();
    name.push(".sqlite");
    PathBuf::from(name)
}

/// A notice, not an error, for a LanceDB folder whose data was not moved to the local file yet.
pub fn unmoved_lancedb_notice(directory: &Path, file: &Path) -> Option<String> {
    let has_lancedb_data =
        directory.join("manifest.json").is_file() || directory.join("chunks.lance").is_dir();
    if !has_lancedb_data || file.exists() {
        return None;
    }
    Some(format!(
        "A LanceDB index was found at {}, but it has not been moved to {} yet. Files will be embedded again; the move keeps the vectors.",
        directory.display(),
        file.display()
    ))
}

/// An opened local store, with every notice about how it was opened joined in one text.
pub struct OpenedLocal {
    pub store: LocalStore,
    pub notice: Option<String>,
}

/// Opens the local store for a LanceDB folder or for the default location.
pub fn open_local_for_settings(
    directory: &Path,
    model: &str,
    dimension: usize,
) -> Result<OpenedLocal> {
    let file = local_file_for(directory);
    let unmoved = unmoved_lancedb_notice(directory, &file);
    let store = open_local_store(&LocalOptions::new(&file, model, dimension))?;
    let notice = match (unmoved, store.notice().map(str::to_string)) {
        (Some(first), Some(second)) => Some(format!("{first}\n{second}")),
        (first, second) => first.or(second),
    };
    Ok(OpenedLocal { store, notice })
}
