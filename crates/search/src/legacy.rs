//! Data written by the old version for one workspace. Only entries with its exact names, inside the program's own
//! data folder and not reached through a link, are ever deleted. Everything else is only reported.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyTarget {
    pub workspace: PathBuf,
    /// The program's data folder. Nothing outside it is deleted.
    pub data_directory: PathBuf,
    /// This project's index folder, inside the data folder.
    pub storage_dir: PathBuf,
    /// A LanceDB folder the person chose; it belongs to them, so it is never deleted from.
    pub lancedb_directory: Option<PathBuf>,
    /// True when Qdrant is the chosen store; the old collection is on their server and stays there.
    pub qdrant: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyIndex {
    /// Old entries that `remove_legacy_index` may delete.
    pub removable: Vec<PathBuf>,
    /// Old data left in place, described for the person.
    pub kept: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Direct,
    Unsafe,
    Absent,
}

/// The old version used the whole hash for its cache file and the first 16 hex characters for store names.
fn workspace_hash(workspace: &Path) -> String {
    let digest = Sha256::digest(workspace.to_string_lossy().as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn store_name(workspace: &Path) -> String {
    let base =
        workspace.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{base}-{}", &workspace_hash(workspace)[..16])
}

pub fn find_legacy_index(target: &LegacyTarget) -> Result<LegacyIndex> {
    let hash = workspace_hash(&target.workspace);
    let own = [
        target.storage_dir.join("lancedb").join(store_name(&target.workspace)),
        target.storage_dir.join(format!("roo-index-cache-{hash}.json")),
    ];
    let mut found = LegacyIndex::default();
    for path in own {
        match reach_of(&target.data_directory, &path).map_err(|source| io_error(&path, source))? {
            Reach::Direct => found.removable.push(path),
            Reach::Unsafe => {
                found.kept.push(format!("{} (a link, or outside the data folder)", path.display()))
            }
            Reach::Absent => {}
        }
    }
    if let Some(directory) = &target.lancedb_directory {
        let chosen = directory.join(store_name(&target.workspace));
        if exists(&chosen).map_err(|source| io_error(&chosen, source))? {
            found.kept.push(format!("{} (in your lancedb.directory)", chosen.display()));
        }
    }
    // Not looked up on the server: it is only mentioned when other traces show there was an old index.
    if target.qdrant && !(found.removable.is_empty() && found.kept.is_empty()) {
        found.kept.push(format!("Qdrant collection ws-{}", &hash[..16]));
    }
    Ok(found)
}

pub fn remove_legacy_index(target: &LegacyTarget) -> Result<LegacyIndex> {
    // Looked up again right before deleting, so a link put there in the meantime is noticed.
    let found = find_legacy_index(target)?;
    for path in &found.removable {
        remove_entry(path).map_err(|source| io_error(path, source))?;
    }
    Ok(found)
}

/// Removes a folder tree or a file. Links inside a folder are removed, never followed.
fn remove_entry(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// How a path is reached from the data folder: direct through real folders only, unsafe through a link or from
/// outside, or absent when it is not there.
fn reach_of(data_directory: &Path, path: &Path) -> io::Result<Reach> {
    let Ok(inside) = path.strip_prefix(data_directory) else {
        return Ok(if exists(path)? { Reach::Unsafe } else { Reach::Absent });
    };
    if inside.as_os_str().is_empty() {
        return Ok(if exists(path)? { Reach::Unsafe } else { Reach::Absent });
    }
    let mut current = data_directory.to_path_buf();
    for part in inside.components() {
        current.push(part);
        match stat_if_present(&current)? {
            None => return Ok(Reach::Absent),
            Some(info) if info.file_type().is_symlink() => {
                return Ok(if exists(path)? { Reach::Unsafe } else { Reach::Absent });
            }
            Some(_) => {}
        }
    }
    Ok(Reach::Direct)
}

fn exists(path: &Path) -> io::Result<bool> {
    Ok(stat_if_present(path)?.is_some())
}

fn stat_if_present(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(info) => Ok(Some(info)),
        Err(error)
            if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io { path: path.to_path_buf(), source }
}
