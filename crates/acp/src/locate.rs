use std::path::{Path, PathBuf};

/// Finds a program on the user's PATH. Relative PATH entries and folders inside `project` are
/// skipped, so an untrusted project can never supply the program.
pub fn find_program(name: &str, project: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute() && !yukioshi_agent_resolve::is_inside(dir, project))
        .collect();
    yukioshi_agent_resolve::find_in_dirs(
        dirs.iter().map(PathBuf::as_path),
        name,
        &yukioshi_agent_resolve::default_exts(),
    )
}
