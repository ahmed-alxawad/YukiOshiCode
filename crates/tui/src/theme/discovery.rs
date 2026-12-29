//! Finds theme files in configuration folders. Each folder's `themes` subfolder is read; a later folder's file of the
//! same name replaces an earlier one.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::error::ThemeError;

/// Reads every `*.json` file in each `<directory>/themes` folder, in the order the directories are given. A missing
/// folder is skipped. Files within a folder are read in path order.
pub fn discover_themes(directories: &[PathBuf]) -> Result<BTreeMap<String, Value>, ThemeError> {
    let mut themes = BTreeMap::new();
    for directory in directories {
        for file in theme_files(&directory.join("themes"))? {
            let name = file
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = fs::read_to_string(&file)
                .map_err(|source| ThemeError::ReadFile { path: file.clone(), source })?;
            let value = serde_json::from_str(&text)
                .map_err(|source| ThemeError::ParseFile { path: file.clone(), source })?;
            themes.insert(name, value);
        }
    }
    Ok(themes)
}

/// The `*.json` files of one folder, sorted by path. A folder that does not exist has no files.
fn theme_files(folder: &Path) -> Result<Vec<PathBuf>, ThemeError> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(ThemeError::ReadDirectory { path: folder.to_path_buf(), source });
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|source| ThemeError::ReadDirectory { path: folder.to_path_buf(), source })?;
        let path = entry.path();
        let is_json = path.extension().is_some_and(|extension| extension == "json");
        // Following links means a link to a folder is skipped, where the TypeScript code fails to read it.
        if is_json && path.is_file() {
            files.push(path);
        }
    }
    files.sort_by_key(|path| path.to_string_lossy().into_owned());
    Ok(files)
}
