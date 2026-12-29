//! Finds the settings files and folders of a project, the user and the system, in load order (later wins).
//!
//! Walks from the project folder up to the file system root, so a repository's parents can hold settings too. The
//! global config folder reads its own nested entries but never its ancestors'. The user's own `~/.opencode` and
//! `~/.yukioshi` are read wherever YukiOshi was started, as released versions did.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::paths;

/// The settings file names of released versions. Later names win over earlier ones.
pub const NAMES: &[&str] = &["opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"];

/// Folder names that hold settings in a project or in the home folder.
const FOLDERS: &[&str] = &[".claude", ".agents", ".yukioshi", ".opencode"];

/// One discovered path and whether it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub present: bool,
}

/// Every eligible settings source, lowest priority first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    pub system: Option<Entry>,
    /// The Windows Group Policy registry key is read on Windows only; this is whether that step applies.
    pub registry: bool,
    /// The first macOS managed preference file that exists, when managed preferences apply.
    pub preferences: Option<PathBuf>,
    pub global: Option<PathBuf>,
    pub explicit: Option<PathBuf>,
    pub direct: Vec<PathBuf>,
    pub project: Vec<Entry>,
    pub claude: Vec<PathBuf>,
    pub agents: Vec<PathBuf>,
}

/// How the system configuration folder is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum System {
    /// The platform's own folder.
    Platform,
    /// No system folder at all.
    Disabled,
    /// A folder given by the caller, which replaces the platform folder.
    Path(PathBuf),
}

/// What discovery starts from and which sources it may use.
#[derive(Debug, Clone)]
pub struct Options {
    /// The folder the session runs in.
    pub start: PathBuf,
    /// The user's home folder.
    pub home: PathBuf,
    /// The global config folder.
    pub global_config: PathBuf,
    pub system: System,
    /// The operating system name as Node reports it: `linux`, `darwin` or `win32`.
    pub platform: String,
    pub windows_root: PathBuf,
    /// Read the user's global sources (and the home folders).
    pub global: bool,
    /// Read the project's folders and files.
    pub project: bool,
    /// Read the `.claude` folders.
    pub claude: bool,
    /// A settings file given on the command line.
    pub file: Option<PathBuf>,
    /// The user's name, used for the per-user macOS managed preferences.
    pub user: String,
}

/// The system configuration folder for a platform.
pub fn system_directory(platform: &str, windows_root: &Path) -> PathBuf {
    match platform {
        "darwin" => PathBuf::from("/Library/Application Support/yukioshi"),
        "win32" => {
            // The drive Windows runs from, never `%ProgramData%`: the launcher's environment must not pick the folder.
            let text = windows_root.to_string_lossy();
            let drive = match text.as_bytes() {
                [letter, b':', b'\\', ..] if letter.is_ascii_alphabetic() => text[..3].to_string(),
                _ => "\\".to_string(),
            };
            PathBuf::from(format!("{drive}ProgramData\\yukioshi"))
        }
        _ => PathBuf::from("/etc/yukioshi"),
    }
}

/// macOS managed preference files, most specific first. A user name that is not one path part is ignored.
pub fn preference_paths(user: &str) -> Vec<String> {
    let domains = ["com.yukioshi.managed", "ai.opencode.managed"];
    let personal = !user.is_empty() && user != "." && user != ".." && !user.contains(['/', '\0']);
    let mut paths = Vec::new();
    for domain in domains {
        if personal {
            paths.push(format!("/Library/Managed Preferences/{user}/{domain}.plist"));
        }
        paths.push(format!("/Library/Managed Preferences/{domain}.plist"));
    }
    paths
}

/// Windows Group Policy key whose `Config` value holds managed settings.
pub const REGISTRY_KEY: &str = "HKLM\\SOFTWARE\\Policies\\yukioshi";

/// The project's personal folder under the global config folder.
pub fn overlay_path(global_config: &Path, project_id: &str) -> PathBuf {
    global_config.join("project").join(project_id)
}

/// Lists the lowercase entry names of a folder, or None when it cannot be listed.
fn listing(dir: &Path) -> Option<BTreeSet<String>> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut names = BTreeSet::new();
    for entry in entries.flatten() {
        names.insert(entry.file_name().to_string_lossy().to_lowercase());
    }
    Some(names)
}

/// Every folder from `start` up to the file system root, nearest first.
fn ancestors(start: &Path) -> Vec<PathBuf> {
    start.ancestors().map(Path::to_path_buf).collect()
}

/// The candidates looked for in each folder, in priority order (lowest first). The yukioshi names come before the
/// opencode ones in the reversed list, so a yukioshi file wins over an opencode file in the same folder.
fn candidates() -> Vec<String> {
    let mut names: Vec<String> = FOLDERS.iter().map(|name| (*name).to_string()).collect();
    names.extend(NAMES.iter().rev().map(|name| (*name).to_string()));
    names
}

/// Finds the sources. The project's ancestor folders are read even when a parent is the global folder.
pub fn discover(options: &Options) -> Sources {
    let cwd = std::env::current_dir().unwrap_or_default();
    let system = match &options.system {
        System::Disabled => None,
        System::Path(path) => Some(paths::lexical_resolve(&cwd, &path.to_string_lossy())),
        System::Platform => Some(system_directory(&options.platform, &options.windows_root)),
    };
    let config_dirs: Vec<PathBuf> =
        system.iter().cloned().chain(std::iter::once(options.global_config.clone())).collect();
    let global_claude = options.home.join(".claude");
    let global_agents = options.home.join(".agents");
    let global_roots: Vec<PathBuf> = config_dirs
        .iter()
        .chain([&global_claude, &global_agents])
        .map(|dir| paths::real_path(dir))
        .collect();
    let current = paths::real_path(&options.start);
    let directories = directories_to_read(options, config_dirs.len(), &global_roots, &current);
    let discovered = scan_candidates(&directories);
    let global_files: Vec<PathBuf> = config_dirs
        .iter()
        .flat_map(|dir| NAMES.iter().map(move |name| paths::real_path(&dir.join(name))))
        .collect();
    let global = options.global;
    let visible: Vec<&Candidate> = discovered
        .iter()
        .filter(|candidate| {
            if global {
                !global_roots.contains(&candidate.resolved)
                    && !global_files.contains(&candidate.resolved)
            } else {
                !global_roots
                    .iter()
                    .any(|root| candidate.resolved == *root || candidate.resolved.starts_with(root))
            }
        })
        .collect();
    let home_folders: Vec<PathBuf> = if global {
        [".opencode", ".yukioshi"]
            .iter()
            .map(|name| options.home.join(name))
            .filter(|path| paths::is_dir(path))
            .collect()
    } else {
        Vec::new()
    };
    let home_roots: Vec<PathBuf> = home_folders.iter().map(|path| paths::real_path(path)).collect();
    let items: Vec<PathBuf> = visible.iter().map(|candidate| candidate.item.clone()).collect();
    let platform_managed = global && options.system == System::Platform;
    let preferences = (platform_managed && options.platform == "darwin")
        .then(|| {
            preference_paths(&options.user)
                .into_iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
        })
        .flatten();

    let direct: Vec<PathBuf> =
        items.iter().filter(|item| !is_folder_name(item)).rev().cloned().collect();
    let mut project: Vec<Entry> = visible
        .iter()
        .filter(|candidate| {
            is_project_folder(&candidate.item) && !home_roots.contains(&candidate.resolved)
        })
        .rev()
        .map(|candidate| Entry {
            path: candidate.item.clone(),
            present: candidate.exists && paths::is_dir(&candidate.item),
        })
        .collect();
    project.extend(home_folders.iter().map(|path| Entry { path: path.clone(), present: true }));

    Sources {
        system: system.filter(|_| global).map(|path| {
            let present = paths::is_dir(&path);
            Entry { path, present }
        }),
        preferences,
        registry: platform_managed && options.platform == "win32",
        global: global.then(|| options.global_config.clone()),
        explicit: options
            .file
            .as_ref()
            .map(|file| paths::lexical_resolve(&cwd, &file.to_string_lossy())),
        direct,
        project,
        claude: if options.claude {
            folder_sources(&items, ".claude", global.then_some(global_claude.as_path()))
        } else {
            Vec::new()
        },
        agents: folder_sources(&items, ".agents", global.then_some(global_agents.as_path())),
    }
}

/// One candidate path: where it was looked for, its real path, and whether the listing or a probe found it.
struct Candidate {
    item: PathBuf,
    resolved: PathBuf,
    exists: bool,
}

fn directories_to_read(
    options: &Options,
    config_len: usize,
    global_roots: &[PathBuf],
    current: &Path,
) -> Vec<PathBuf> {
    if !options.project {
        return Vec::new();
    }
    let at_global_root = global_roots.iter().take(config_len).any(|root| root == current);
    if at_global_root { vec![current.to_path_buf()] } else { ancestors(current) }
}

/// For each folder, the candidate paths with their real path and whether each exists.
fn scan_candidates(directories: &[PathBuf]) -> Vec<Candidate> {
    let mut found = Vec::new();
    for directory in directories {
        let parent = paths::real_path(directory);
        let names = listing(&parent);
        for name in candidates() {
            let lowered = name.to_lowercase();
            let listed = names.as_ref().map(|set| set.contains(&lowered));
            let resolved = paths::real_path(&parent.join(&name));
            let exists = listed.unwrap_or(true) && resolved.exists();
            found.push(Candidate { item: directory.join(&name), resolved, exists });
        }
    }
    found
}

fn is_folder_name(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some(".agents" | ".claude" | ".yukioshi" | ".opencode")
    )
}

fn is_project_folder(path: &Path) -> bool {
    matches!(path.file_name().and_then(|name| name.to_str()), Some(".yukioshi" | ".opencode"))
}

/// The global folder first (when global sources are on), then the folders of that name, nearest last.
fn folder_sources(items: &[PathBuf], name: &str, global: Option<&Path>) -> Vec<PathBuf> {
    let mut result: Vec<PathBuf> = global.map(Path::to_path_buf).into_iter().collect();
    for item in items.iter().rev() {
        if item.file_name().and_then(|file| file.to_str()) == Some(name) && !result.contains(item) {
            result.push(item.clone());
        }
    }
    result
}
