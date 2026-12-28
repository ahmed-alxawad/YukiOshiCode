//! The one program search of the workspace. Only absolute PATH entries are searched, and never
//! the working folder or a folder inside a project. File names that Windows reads as another file
//! (a trailing dot or space, an NTFS stream after ':') are refused, and so are batch files, which
//! Windows would start through cmd.exe.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// Whether Windows reads the name as another file: it drops trailing dots and spaces, and a ':'
/// starts an NTFS stream such as `name.cmd::$DATA`.
pub fn is_refused_name(name: &str) -> bool {
    name.ends_with(['.', ' ']) || name.contains(':')
}

/// Whether Windows would start the file name through cmd.exe. A refused name counts as a batch
/// file too, so that it is never started as a native program.
pub fn is_batch_name(name: &str) -> bool {
    if is_refused_name(name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

/// Whether the path names a batch file (see [`is_batch_name`]).
pub fn is_batch_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| is_batch_name(&name.to_string_lossy()))
}

/// The extensions of Windows' PATHEXT (`.COM;.EXE;.BAT;.CMD`), with empty entries dropped.
pub fn pathext_list(pathext: &str) -> Vec<String> {
    pathext.split(';').filter(|ext| !ext.is_empty()).map(str::to_owned).collect()
}

/// The extensions to try: PATHEXT on Windows, none elsewhere.
pub fn default_exts() -> Vec<String> {
    if cfg!(windows) {
        pathext_list(&std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned()))
    } else {
        Vec::new()
    }
}

/// The file names a program name is tried as. A name with an extension is tried as it is.
pub fn candidate_names(name: &str, exts: &[String]) -> Vec<String> {
    if exts.is_empty() || Path::new(name).extension().is_some() {
        return vec![name.to_owned()];
    }
    exts.iter().map(|ext| format!("{name}{ext}")).collect()
}

/// The first usable program named `name` in the absolute `dirs`, in order. Refused names are
/// skipped.
pub fn find_in_dirs<'a>(
    dirs: impl IntoIterator<Item = &'a Path>,
    name: &str,
    exts: &[String],
) -> Option<PathBuf> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return None;
    }
    let files = candidate_names(name, exts);
    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        for file in &files {
            if is_refused_name(file) {
                continue;
            }
            let candidate = dir.join(file);
            if is_program(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Searches the PATH value for `name`. Relative and empty entries are skipped, and so is the
/// folder `cwd` when it is given.
pub fn find_in(name: &str, path: &OsStr, cwd: Option<&Path>, exts: &[String]) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !cwd.is_some_and(|cwd| same_folder(dir, cwd)))
        .collect();
    find_in_dirs(dirs.iter().map(PathBuf::as_path), name, exts)
}

/// Whether `dir` is `folder` or lies inside it. Both are compared as they are on disk.
pub fn is_inside(dir: &Path, folder: &Path) -> bool {
    let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    dir.starts_with(folder)
}

fn same_folder(dir: &Path, cwd: &Path) -> bool {
    match (fs::canonicalize(dir), fs::canonicalize(cwd)) {
        (Ok(dir), Ok(cwd)) => dir == cwd,
        _ => dir == cwd,
    }
}

/// Whether the path is a file that can run (on Unix, one with an execute bit).
pub fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && is_executable(&meta))
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailing_dot_or_space_or_stream_is_a_refused_batch_name() {
        for name in ["claude.cmd.", "claude.cmd ", "claude.cmd::$DATA", "claude.bat.", "a.exe."] {
            assert!(is_refused_name(name), "{name}");
            assert!(is_batch_name(name), "{name}");
        }
        assert!(!is_refused_name("claude.cmd"));
    }

    #[test]
    fn batch_names_are_recognized_in_any_case() {
        assert!(is_batch_name("claude.CMD"));
        assert!(is_batch_name("run.Bat"));
        assert!(is_batch_file(Path::new(r"C:\x\claude.CMD")));
        assert!(!is_batch_name("claude.exe"));
        assert!(!is_batch_file(Path::new("claude.exe")));
    }

    #[test]
    fn pathext_drops_empty_entries() {
        assert_eq!(pathext_list(".COM;;.EXE;"), vec![".COM", ".EXE"]);
    }

    #[test]
    fn a_name_with_an_extension_is_tried_as_it_is() {
        let exts = pathext_list(".EXE;.CMD");
        assert_eq!(candidate_names("claude", &exts), vec!["claude.EXE", "claude.CMD"]);
        assert_eq!(candidate_names("claude.cmd", &exts), vec!["claude.cmd"]);
        assert_eq!(candidate_names("claude", &[]), vec!["claude"]);
    }

    fn write_program(dir: &Path, name: &str, mode: u32) {
        fs::create_dir_all(dir).unwrap();
        let file = dir.join(name);
        fs::write(&file, "x").unwrap();
        set_mode(&file, mode);
    }

    #[cfg(unix)]
    fn set_mode(file: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(not(unix))]
    fn set_mode(_: &Path, _: u32) {}

    #[test]
    fn relative_and_empty_entries_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        write_program(&bin, "tool", 0o755);
        let cwd = root.path().join("cwd");
        fs::create_dir_all(&cwd).unwrap();
        // An empty entry is what split_paths yields for an empty part of PATH.
        let path =
            std::env::join_paths([PathBuf::from("relative"), PathBuf::new(), bin.clone()]).unwrap();
        assert_eq!(find_in("tool", &path, Some(&cwd), &[]), Some(bin.join("tool")));
        assert_eq!(find_in("tool", OsStr::new("relative::"), None, &[]), None);
    }

    #[test]
    fn the_working_folder_is_never_searched() {
        let root = tempfile::tempdir().unwrap();
        let (here, bin) = (root.path().join("here"), root.path().join("bin"));
        write_program(&here, "tool", 0o755);
        write_program(&bin, "tool", 0o755);
        let path = std::env::join_paths([&here, &bin]).unwrap();
        assert_eq!(find_in("tool", &path, Some(&here), &[]), Some(bin.join("tool")));
    }

    #[test]
    fn a_refused_name_is_never_found() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        write_program(&bin, "claude.cmd.", 0o755);
        let path = std::env::join_paths([&bin]).unwrap();
        assert_eq!(find_in("claude.cmd.", &path, None, &[]), None);
    }

    #[test]
    fn a_missing_program_is_not_found() {
        let root = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([root.path()]).unwrap();
        assert_eq!(find_in("nothing-here", &path, None, &[]), None);
    }

    #[test]
    fn a_folder_inside_another_is_inside_it() {
        let root = tempfile::tempdir().unwrap();
        let inner = root.path().join("project/sub");
        fs::create_dir_all(&inner).unwrap();
        assert!(is_inside(&inner, &root.path().join("project")));
        assert!(is_inside(&root.path().join("project"), &root.path().join("project")));
        assert!(!is_inside(root.path(), &root.path().join("project")));
    }
}
