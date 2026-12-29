//! Where YukiOshi keeps its global folders, and the lexical and real-path helpers the loader uses on them.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The environment as a map. The app passes the process environment; tests pass a made-up one.
pub type Env = BTreeMap<String, String>;

const APP: &str = "yukioshi";

/// The XDG base folders, each already joined with the app name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub tmp: PathBuf,
}

/// An XDG variable counts only when it is set and not empty, as in `process.env.X || fallback`.
fn xdg(env: &Env, name: &str) -> Option<PathBuf> {
    env.get(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Derives the base folders from XDG variables, falling back to the home folder when there is one.
pub fn roots(env: &Env, home: Option<&Path>, tmp: &Path) -> Roots {
    let under_home = |xdg_name: &str, relative: &[&str]| {
        xdg(env, xdg_name).or_else(|| {
            home.map(|home| relative.iter().fold(home.to_path_buf(), |path, part| path.join(part)))
        })
    };
    let pick = |base: Option<PathBuf>| base.unwrap_or_default().join(APP);
    Roots {
        data: pick(under_home("XDG_DATA_HOME", &[".local", "share"])),
        cache: pick(under_home("XDG_CACHE_HOME", &[".cache"])),
        config: pick(under_home("XDG_CONFIG_HOME", &[".config"])),
        state: pick(under_home("XDG_STATE_HOME", &[".local", "state"])),
        tmp: tmp.join(APP),
    }
}

/// The user's home folder: YUKIOSHI_TEST_HOME when it is set (even empty), else the system home.
pub fn home(env: &Env, system_home: Option<&Path>) -> Option<PathBuf> {
    match env.get("YUKIOSHI_TEST_HOME") {
        Some(value) => Some(PathBuf::from(value)),
        None => system_home.map(Path::to_path_buf),
    }
}

/// The config folder in force: YUKIOSHI_CONFIG_DIR when set, else the XDG one.
pub fn config_dir(env: &Env, roots: &Roots) -> PathBuf {
    env.get("YUKIOSHI_CONFIG_DIR").map_or_else(|| roots.config.clone(), PathBuf::from)
}

/// The folders that hold the local server's sign-in. An empty YUKIOSHI_CONFIG_DIR counts as no folder,
/// because resolving "" would name the working directory and hide it from agents.
pub fn server_folders(env: &Env, roots: &Roots) -> Vec<PathBuf> {
    let configured = config_dir(env, roots);
    let configured =
        if configured.as_os_str().is_empty() { roots.config.clone() } else { configured };
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in [configured, roots.config.clone(), roots.state.clone()] {
        let absolute = lexical_resolve(&cwd, &folder.to_string_lossy());
        if !folders.contains(&absolute) {
            folders.push(absolute);
        }
    }
    folders
}

/// Resolves `target` against `base` without touching the disk, removing `.` and `..` parts.
pub fn lexical_resolve(base: &Path, target: &str) -> PathBuf {
    let joined =
        if Path::new(target).is_absolute() { PathBuf::from(target) } else { base.join(target) };
    let mut parts: Vec<Component> = Vec::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(component),
            },
            other => parts.push(other),
        }
    }
    parts.iter().collect()
}

/// The real path of an existing or missing location. A missing tail is joined onto the real path of the longest
/// existing ancestor, so a symlinked folder still resolves through its target.
pub fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real_path(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// Whether `inner` is `outer` itself or lies inside it. Both are compared as whole path parts.
pub fn contains(outer: &Path, inner: &Path) -> bool {
    inner.starts_with(outer)
}

/// Whether a path exists as a directory. A path that cannot be checked counts as absent.
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// Reads a file as UTF-8, replacing bad bytes, as Node's `readFile(..., "utf8")` does.
pub fn read_text(path: &Path) -> io::Result<String> {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}
