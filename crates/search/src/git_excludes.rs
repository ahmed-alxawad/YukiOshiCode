//! The ignore rules git keeps outside the tree: the repository's `info/exclude` and the user's global excludes file.
//!
//! The files are read here and git is never started, so nothing in the project can make this run a program. The
//! repository's own git config is not read.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::error::Result;
use crate::paths::{is_missing, resolve_from};

/// The patterns git would use from outside the tree, and where the workspace sits in its repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitExcludes {
    /// Global patterns first, so that the repository's own override them.
    pub patterns: Vec<String>,
    /// The workspace relative to the top of its repository: "" or ending in "/".
    pub prefix: String,
}

/// The few environment values that decide which files are read. Empty values count as unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitEnv {
    pub home: PathBuf,
    pub xdg_config_home: Option<PathBuf>,
    pub git_config_global: Option<PathBuf>,
}

impl GitEnv {
    /// Reads the real environment. An unknown home folder leaves `home` empty.
    pub fn from_process() -> Self {
        let non_empty = |name: &str| {
            std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
        };
        let home = non_empty("HOME").or_else(std::env::home_dir).unwrap_or_default();
        Self {
            home,
            xdg_config_home: non_empty("XDG_CONFIG_HOME"),
            git_config_global: non_empty("GIT_CONFIG_GLOBAL"),
        }
    }
}

/// A chain of includes longer than this is a loop.
const MAX_INCLUDE_DEPTH: usize = 10;

static HEADER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\[([^\]]*)\]").ok());
static ENTRY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z][A-Za-z0-9-]*)\s*=\s*([^\r\n\x{2028}\x{2029}]*)$").ok()
});
static GITDIR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^gitdir:\s*(.+?)\s*$").ok());

/// Reads the excludes that apply to a workspace folder. The `root` is not created or changed.
pub fn read_git_excludes(root: &Path, env: &GitEnv) -> Result<GitExcludes> {
    let home = env.home.as_path();
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let repository = find_repository(&root, home)?;
    let top = repository.as_ref().map_or_else(|| root.clone(), |repo| repo.top.clone());
    let xdg = env.xdg_config_home.clone().unwrap_or_else(|| home.join(".config"));
    let configs = match &env.git_config_global {
        Some(global) => vec![global.clone()],
        None => vec![xdg.join("git").join("config"), home.join(".gitconfig")],
    };
    let mut chosen: Option<String> = None;
    for file in &configs {
        if let Some(found) = excludes_file_in(file, home, 0)? {
            chosen = Some(found);
        }
    }
    let mut files = vec![match &chosen {
        None => xdg.join("git").join("ignore"),
        Some(value) => resolve_from(&top, value),
    }];
    if let Some(repo) = &repository {
        files.push(repo.common_dir.join("info").join("exclude"));
    }
    let prefix = relative_prefix(&top, &root);
    let mut patterns = Vec::new();
    for file in &files {
        if let Some(text) = read_if_present(file)? {
            patterns.push(text);
        }
    }
    Ok(GitExcludes { patterns, prefix })
}

struct Repository {
    top: PathBuf,
    common_dir: PathBuf,
}

/// Walks up from the workspace; a repository of the home folder itself does not count for the projects in it.
fn find_repository(root: &Path, home: &Path) -> Result<Option<Repository>> {
    let mut folder = root.to_path_buf();
    while folder != home {
        if let Some(common_dir) = common_dir_of(&folder.join(".git"))? {
            return Ok(Some(Repository { top: folder, common_dir }));
        }
        match folder.parent() {
            Some(parent) if parent != folder => folder = parent.to_path_buf(),
            _ => break,
        }
    }
    Ok(None)
}

/// In a worktree `.git` is a file naming its git folder, which names the folder shared with the main checkout.
fn common_dir_of(dot_git: &Path) -> Result<Option<PathBuf>> {
    let info = match fs::metadata(dot_git) {
        Ok(info) => info,
        Err(error) if is_missing(&error) => return Ok(None),
        Err(source) => return Err(crate::Error::Io { path: dot_git.to_path_buf(), source }),
    };
    if info.is_dir() {
        return Ok(Some(dot_git.to_path_buf()));
    }
    let text = read_text(dot_git)?;
    let Some(named) = GITDIR.as_ref().and_then(|re| re.captures(&text)).and_then(|cap| cap.get(1))
    else {
        return Ok(None);
    };
    let Some(parent) = dot_git.parent() else {
        return Ok(None);
    };
    let git_dir = resolve_from(parent, named.as_str());
    match read_if_present(&git_dir.join("commondir"))? {
        Some(common) if !common.trim().is_empty() => {
            Ok(Some(resolve_from(&git_dir, common.trim())))
        }
        _ => Ok(Some(git_dir)),
    }
}

/// The last `core.excludesFile` of a config file of the user, following its unconditional includes.
fn excludes_file_in(file: &Path, home: &Path, depth: usize) -> Result<Option<String>> {
    if depth > MAX_INCLUDE_DEPTH {
        return Ok(None);
    }
    let Some(text) = read_if_present(file)? else {
        return Ok(None);
    };
    let (Some(header_re), Some(entry_re)) = (HEADER.as_ref(), ENTRY.as_ref()) else {
        return Ok(None);
    };
    let mut section = String::new();
    let mut found: Option<String> = None;
    for raw in text.split('\n') {
        let mut line = crate::paths::js_trim(raw);
        if let Some(header) = header_re.captures(line) {
            section = header[1].trim().to_lowercase();
            let whole = header.get(0).map_or(0, |m| m.end());
            line = crate::paths::js_trim(&line[whole..]);
        }
        let Some(entry) = entry_re.captures(line) else {
            continue;
        };
        let key = format!("{}.{}", section, entry[1].to_lowercase());
        if key != "core.excludesfile" && key != "include.path" {
            continue;
        }
        let value = expand_home(&config_value(&entry[2]), home);
        if key == "core.excludesfile" {
            found = Some(value);
        } else {
            let included = resolve_from(file.parent().unwrap_or(Path::new("")), &value);
            if let Some(deeper) = excludes_file_in(&included, home, depth + 1)? {
                found = Some(deeper);
            }
        }
    }
    Ok(found)
}

/// Removes quotes, escapes and a trailing comment, as git reads a value.
fn config_value(raw: &str) -> String {
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    value.push(next);
                }
            }
            '"' => quoted = !quoted,
            '#' | ';' if !quoted => break,
            _ => value.push(c),
        }
    }
    value.trim().to_string()
}

fn expand_home(value: &str, home: &Path) -> String {
    if value == "~" {
        return home.to_string_lossy().into_owned();
    }
    match value.strip_prefix("~/") {
        Some(rest) => home.join(rest).to_string_lossy().into_owned(),
        None => value.to_string(),
    }
}

/// The workspace folder below the repository top, as a forward-slash prefix.
fn relative_prefix(top: &Path, root: &Path) -> String {
    let rest = root.strip_prefix(top).unwrap_or(Path::new(""));
    let parts: Vec<String> = rest
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() { String::new() } else { format!("{}/", parts.join("/")) }
}

/// A missing file has no rules. Any other read failure is an error, since the file may name private paths.
fn read_if_present(file: &Path) -> Result<Option<String>> {
    match fs::metadata(file) {
        Ok(info) if info.is_dir() => Ok(None),
        Ok(_) => read_text(file).map(Some),
        Err(error) if is_missing(&error) => Ok(None),
        Err(source) => Err(crate::Error::Io { path: file.to_path_buf(), source }),
    }
}

/// Reads a file as UTF-8, replacing bad bytes the same way Node does.
fn read_text(file: &Path) -> Result<String> {
    fs::read(file)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .map_err(|source| crate::Error::Io { path: file.to_path_buf(), source })
}
