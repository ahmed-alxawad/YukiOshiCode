use std::path::{Path, PathBuf};

use crate::platform;

/// Finds a program on the user's PATH. Relative PATH entries and folders inside `project` are
/// skipped, so an untrusted project can never supply the program.
pub fn find_program(name: &str, project: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names = platform::executable_names(name);
    for dir in std::env::split_paths(&path) {
        if !dir.is_absolute() || dir.starts_with(project) {
            continue;
        }
        for candidate in &names {
            let file = dir.join(candidate);
            if std::fs::metadata(&file).is_ok_and(|meta| meta.is_file()) {
                return Some(file);
            }
        }
    }
    None
}
