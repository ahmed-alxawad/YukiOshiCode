//! Turns a job's jail into the folders one sandboxed program may see, on every system. The
//! platform modules only write these folders out as bubblewrap arguments or Seatbelt rules.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use yukioshi_agent_protocol::{Access, Network};

use crate::agent::{
    Agent, Entry, HOME_READ_ONLY, Homes, PROTECTED_GIT_NAMES, PROTECTED_PROJECT_NAMES,
    SECRET_HOME_PATHS, Write,
};
use crate::error::SandboxError;
use crate::placeholder::Placed;
use crate::plan::{is_within_in, path_text};

/// Letter case is ignored only where Windows ignores it; Linux and macOS compare paths exactly.
const IGNORE_CASE: bool = cfg!(windows);

/// Whether `path` lies inside `base` or is `base`. With `ignore_case` the Windows rule is used; without it
/// the check is `Path::starts_with`, as before.
fn inside(path: &Path, base: &Path, ignore_case: bool) -> bool {
    if ignore_case {
        is_within_in(&path_text(path), &path_text(base), true)
    } else {
        path.starts_with(base)
    }
}

/// Whether two paths name the same place, by the same rule as `inside`.
fn same_place(first: &Path, second: &Path, ignore_case: bool) -> bool {
    if ignore_case {
        inside(first, second, true) && inside(second, first, true)
    } else {
        first == second
    }
}

/// The places a sandbox is built from: the home folder, YukiOshi's own backend folder, and the
/// folder that holds one endpoint folder per job for the job tools.
#[derive(Debug, Clone)]
pub struct Layout {
    pub home: PathBuf,
    pub backend: PathBuf,
    pub job_tools: PathBuf,
}

/// The relay that the program reaches at the `service` level: its Unix socket, and the loopback port
/// that its forwarder listens on inside the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayEnd {
    pub socket: PathBuf,
    pub port: u16,
}

/// What one job may do: its agent, its project, whether it may write there, and its network.
#[derive(Debug, Clone)]
pub struct Jail {
    pub agent: Agent,
    pub project: PathBuf,
    pub access: Access,
    pub network: Network,
    /// The job's own endpoint folder for the job tools. Only this folder is visible of them.
    pub endpoint: Option<PathBuf>,
    /// The relay of the `service` level, when it is started for this program.
    pub relay: Option<RelayEnd>,
}

impl Jail {
    /// The jail of a program that starts without a job, such as a version or quota query. It only
    /// reads its folder: a query must not get write access to whatever folder it starts in, and a
    /// folder with no job has no placeholders to protect it. Network on.
    pub fn for_program(program: &Path, cwd: &Path) -> Jail {
        Jail {
            agent: Agent::from_program(program),
            project: cwd.to_path_buf(),
            access: Access::ReadOnly,
            network: Network::Full,
            endpoint: None,
            relay: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Folder,
    File,
}

/// A folder or file the program may see and change, or only see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub path: PathBuf,
    pub kind: TargetKind,
    pub writable: bool,
}

/// A folder or file the program may not see at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub kind: TargetKind,
}

/// What one sandboxed program sees. Every path is the real location, with links resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// The home folder, visible read-only as a base for the program's own tools.
    pub home: Option<PathBuf>,
    pub network: Network,
    /// The relay of the `service` level: the socket is reachable, and the loopback port.
    pub relay: Option<RelayEnd>,
    /// The socket of the job's own tools, reachable at every network level. On Windows it is a named
    /// pipe with its own permission list, and this is `None`.
    pub endpoint: Option<PathBuf>,
    pub roots: Vec<Root>,
    pub hidden: Vec<Target>,
    /// Files that a job sees with other content: a filtered copy of a file of the home folder. Only the
    /// Linux sandbox can show one (by mounting it); elsewhere the file is not shown at all.
    pub replaced: Vec<Replacement>,
    /// The job has a pseudo-terminal of its own as its controlling terminal (set by the starter). Then
    /// the job is not put in a new session, so that the terminal's Ctrl-C reaches it.
    pub own_terminal: bool,
}

/// A file of the home folder that a job sees as another file (`source`), at its own path (`target`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub source: PathBuf,
    pub target: PathBuf,
}

impl Profile {
    /// Hidden targets that no root lies inside: they are covered before the roots are shown.
    pub fn hidden_first(&self) -> impl Iterator<Item = &Target> {
        self.hidden.iter().filter(|target| !self.inside_a_root(&target.path))
    }

    /// Hidden targets inside a root: they are covered after the roots, so the rest of the root
    /// stays visible and the hidden part does not show.
    pub fn hidden_last(&self) -> impl Iterator<Item = &Target> {
        self.hidden.iter().filter(|target| self.inside_a_root(&target.path))
    }

    fn inside_a_root(&self, hidden: &Path) -> bool {
        self.roots.iter().any(|root| inside(hidden, &root.path, IGNORE_CASE) && hidden != root.path)
    }
}

/// Builds the profile of one jail. Folders that a writable root sits in are created now, so that
/// nothing can be planted in them after the start.
///
/// Every placeholder that is used or created is noted in `placed`, so that the caller can hold and
/// release it.
pub(crate) fn resolve(
    layout: &Layout,
    jail: &Jail,
    homes: &Homes,
    placed: &mut Placed,
) -> Result<Profile, SandboxError> {
    let project = existing_folder(&jail.project, "the project folder")?;
    // A linked `.git` is refused before anything reads it: a link must never widen the roots.
    refuse_links_below(&project, &project.join(".git"))?;
    // A project that is the root, the home folder or a parent of the home folder would give the job
    // the home folder itself, whatever the home rules say, so it is refused.
    let home_path = fs::canonicalize(&layout.home).unwrap_or_else(|_| layout.home.clone());
    if project == Path::new("/") || inside(&home_path, &project, IGNORE_CASE) {
        return Err(SandboxError::Refused(format!(
            "the project {} is the root, the home folder or a parent of the home folder",
            project.display()
        )));
    }
    let backend = private_folder(&layout.backend)?;
    refuse_backend_project(&project, &backend)?;
    let job_tools = private_folder(&layout.job_tools)?;
    let home = if layout.home.exists() {
        Some(existing_folder(&layout.home, "the home folder")?)
    } else {
        None
    };
    let may_write = jail.access != Access::ReadOnly;
    // The agent's state database lives in a folder of YukiOshi's own. The agent opens it at start,
    // so it is writable whatever the access level; nothing in the project or the home changes.
    let state =
        jail.agent.state_folder(&backend).map(|folder| private_folder(&folder)).transpose()?;

    let mut roots = Vec::new();
    if let Some(home) = &home {
        for entry in jail.agent.own_entries(home, homes) {
            roots.extend(entry_roots(&entry, home, placed)?);
        }
        // The tool chains and program folders of the allow-list: read-only, when they exist.
        for rel in HOME_READ_ONLY {
            let path = home.join(rel);
            // A link is not followed: its target would be shown read-only from outside the home.
            if is_link(&path) {
                continue;
            }
            if let Ok(meta) = fs::metadata(&path) {
                let kind = if meta.is_dir() { TargetKind::Folder } else { TargetKind::File };
                roots.push(Root { path: fs::canonicalize(&path)?, kind, writable: false });
            }
        }
    }
    if let Some(state) = state {
        roots.push(Root { path: state, kind: TargetKind::Folder, writable: true });
    }
    roots.push(Root { path: project.clone(), kind: TargetKind::Folder, writable: may_write });
    if may_write {
        roots.extend(project_protection(&project, &home_path, placed)?);
    }
    // After the project, so that they stay read-only even in a project that holds them.
    if let Some(home) = &home {
        let mut closed: Vec<PathBuf> = SECRET_HOME_PATHS.iter().map(|rel| home.join(rel)).collect();
        closed.extend(jail.agent.other_entries(home, homes).into_iter().map(|entry| entry.path));
        closed.extend(server_folders(Some(home), homes));
        closed.extend([home.join(".yukioshi"), backend.clone(), job_tools.clone()]);
        roots.extend(
            browser_folders(home, homes, &project, &closed).into_iter().map(|path| Root {
                path,
                kind: TargetKind::Folder,
                writable: false,
            }),
        );
    }
    // The project's `.git` file is read-only: git reads it, and a job that rewrote it could point the
    // next start at another folder.
    let dot_git = project.join(".git");
    if dot_git.is_file() {
        roots.push(Root {
            path: fs::canonicalize(&dot_git)?,
            kind: TargetKind::File,
            writable: false,
        });
    }
    for path in git_folders(&project, &backend)? {
        roots.push(Root { path: path.clone(), kind: TargetKind::Folder, writable: may_write });
        if may_write {
            let mut below = Vec::new();
            git_folders_below(&path, &mut below);
            for folder in std::iter::once(path.clone()).chain(below) {
                roots.extend(git_protection(&folder, &project, &home_path, placed)?);
            }
        }
    }
    if may_write && home_path.join(".gitconfig").is_file() {
        // The user's own global config is read by every commit too, and it may name a folder of the project.
        roots.extend(config_protection(
            &project,
            &home_path,
            &[home_path.join(".gitconfig")],
            placed,
        )?);
    }
    let mut own_endpoint = None;
    if let Some(endpoint) = &jail.endpoint {
        // The endpoint is the job's socket. Its folder holds the job's own tool configuration, so the
        // folder stays read-only and only the socket itself may be written (to connect to it).
        // A link in the job tools folder must not reach another job's socket: links are refused first.
        let endpoint = &written_below(&job_tools, endpoint);
        if inside(endpoint, &job_tools, IGNORE_CASE) {
            refuse_links_below(&job_tools, endpoint)?;
        }
        // On Windows the endpoint is a named pipe, so there is no file: the job sees its folder, and the
        // pipe's own permission list names the job's container.
        let socket = match cfg!(windows) {
            true => existing_folder(endpoint.parent().unwrap_or(endpoint), "the job's folder")?
                .join(endpoint.file_name().unwrap_or_default()),
            false => existing_file(endpoint, "the job's endpoint socket")?,
        };
        let folder = socket.parent().map(Path::to_path_buf).unwrap_or_default();
        if !inside(&folder, &job_tools, IGNORE_CASE) || same_place(&folder, &job_tools, IGNORE_CASE)
        {
            return Err(SandboxError::Refused(format!(
                "the endpoint {} is not inside its own folder in the job tools folder {}",
                socket.display(),
                job_tools.display()
            )));
        }
        roots.push(Root { path: folder, kind: TargetKind::Folder, writable: false });
        if !cfg!(windows) {
            own_endpoint = Some(socket.clone());
            roots.push(Root { path: socket, kind: TargetKind::File, writable: true });
        }
    }
    let mut own_relay = None;
    if let Some(relay) = &jail.relay {
        // The relay socket is written to by the forwarder, so only the socket itself is writable.
        let named = written_below(&job_tools, &relay.socket);
        if inside(&named, &job_tools, IGNORE_CASE) {
            refuse_links_below(&job_tools, &named)?;
        }
        let socket = existing_file(&relay.socket, "the relay socket")?;
        let folder = socket.parent().map(Path::to_path_buf).unwrap_or_default();
        if !inside(&folder, &job_tools, IGNORE_CASE) || same_place(&folder, &job_tools, IGNORE_CASE)
        {
            return Err(SandboxError::Refused(format!(
                "the relay {} is not inside its own folder in the job tools folder {}",
                socket.display(),
                job_tools.display()
            )));
        }
        roots.push(Root { path: folder, kind: TargetKind::Folder, writable: false });
        own_relay = Some(RelayEnd { socket: socket.clone(), port: relay.port });
        roots.push(Root { path: socket, kind: TargetKind::File, writable: true });
    }

    let mut candidates =
        vec![(backend.clone(), TargetKind::Folder), (job_tools.clone(), TargetKind::Folder)];
    if let Some(home) = &home {
        candidates.extend(SECRET_HOME_PATHS.iter().map(|rel| (home.join(rel), TargetKind::Folder)));
        candidates.extend(
            jail.agent.other_entries(home, homes).into_iter().map(|entry| (entry.path, entry.kind)),
        );
    }
    // Settings of YukiOshi in the home folder can hold keys. A job that works inside keeps them.
    if let Some(home) = &home {
        let settings = home.join(".yukioshi");
        if !roots.iter().any(|root| inside(&root.path, &settings, IGNORE_CASE)) {
            candidates.push((settings, TargetKind::Folder));
        }
    }
    let mut hidden = Vec::new();
    for (path, kind) in candidates {
        // A folder that is not on the host has nothing to hide, and the home folder is an empty folder
        // that cannot get a mount point of its own, so such a path is skipped.
        if !path.exists() {
            continue;
        }
        // Under the empty home folder, a path outside every root is not shown anyway. Hiding it would
        // need a mount point inside the read-only home, which cannot be made.
        if home.as_ref().is_some_and(|home| path.starts_with(home))
            && !roots.iter().any(|root| inside(&path, &root.path, IGNORE_CASE))
        {
            continue;
        }
        if let Some(target) = hidden_target(&path, kind, &roots, &[&backend, &job_tools], placed)? {
            hidden.push(target);
        }
    }
    for folder in server_folders(home.as_deref(), homes) {
        if let Some(target) = seal(&folder, home.as_deref(), &roots)? {
            hidden.retain(|other: &Target| other.path != target.path);
            hidden.push(target);
        }
    }
    refuse_roots_in_secrets(&roots, &hidden, &[&backend, &job_tools])?;

    let replaced = match &home {
        Some(home) if jail.agent == Agent::Claude => claude_config_copy(home, &backend)?,
        _ => Vec::new(),
    };
    Ok(Profile {
        home,
        network: jail.network,
        relay: own_relay,
        endpoint: own_endpoint,
        roots,
        hidden,
        replaced,
        own_terminal: false,
    })
}

/// The browsers that Playwright installed, which an agent that tests web pages starts: the usual
/// folder of Linux and of macOS, and the folder of `PLAYWRIGHT_BROWSERS_PATH`. Each only when it
/// exists as a plain folder reached through no link, apart from the project and from every folder
/// that is kept from the job. Nothing else of the cache folder is shown.
fn browser_folders(home: &Path, homes: &Homes, project: &Path, closed: &[PathBuf]) -> Vec<PathBuf> {
    if cfg!(windows) {
        return Vec::new();
    }
    let usual = [".cache/ms-playwright", "Library/Caches/ms-playwright"];
    let named = homes.playwright.iter().filter(|path| named_browser_folder(path, home));
    usual
        .iter()
        .map(|rel| home.join(rel))
        .chain(named.cloned())
        .filter(|path| {
            // Equal to its real place: no link on the way, and no `..`.
            fs::canonicalize(path).is_ok_and(|real| real == *path && real.is_dir())
                && !inside(project, path, IGNORE_CASE)
                && !closed.iter().any(|other| {
                    let other = real_location(other);
                    inside(path, &other, IGNORE_CASE) || inside(&other, path, IGNORE_CASE)
                })
        })
        .collect()
}

/// Whether the variable's folder may be shown: below the home folder, not a dot folder (only the
/// cache folder may be on the way), not the cache or a whole library folder, and holding nothing but
/// what Playwright installs, so that a folder of the user's own files is never taken for it.
fn named_browser_folder(path: &Path, home: &Path) -> bool {
    const INSTALLED: [&str; 7] =
        ["chromium", "chrome", "firefox", "webkit", "ffmpeg", "msedge", "winldd"];
    let Ok(below) = path.strip_prefix(home) else { return false };
    let below = below.strip_prefix(".cache").unwrap_or(below);
    if below.as_os_str().is_empty()
        || below.components().any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
    {
        return false;
    }
    let Ok(entries) = fs::read_dir(path) else { return false };
    let mut browsers = 0;
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if !INSTALLED.iter().any(|start| name.starts_with(start)) || !entry.path().is_dir() {
            return false;
        }
        browsers += 1;
    }
    browsers > 0
}

/// The folders of YukiOshi's local server, which hold its password (`service.json`): the state and
/// config folders at their usual and their moved places, and what the client named. A job that could
/// read the password would control all of YukiOshi.
pub fn server_folders(home: Option<&Path>, homes: &Homes) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(home) = home {
        folders.push(home.join(".config/yukioshi"));
        folders.push(home.join(".local/state/yukioshi"));
    }
    for moved in [&homes.xdg_config, &homes.xdg_state].into_iter().flatten() {
        if moved.is_absolute() {
            folders.push(moved.join("yukioshi"));
        }
    }
    folders.extend(homes.yukioshi_config.clone());
    folders.extend(homes.also_hidden.iter().cloned());
    folders
}

/// The hidden target for a folder of the local server, or `None` when the sandbox does not show its
/// place anyway. A folder that is missing but would be seen is made empty and private first, so that
/// one the server makes later is covered too. It stays: removing it would uncover the place for the
/// jobs that run. A folder that cannot be hidden refuses the job.
fn seal(
    folder: &Path,
    home: Option<&Path>,
    roots: &[Root],
) -> Result<Option<Target>, SandboxError> {
    let cannot = |why: String| {
        SandboxError::Refused(format!(
            "the folder {} of YukiOshi's local server cannot be hidden: {why}",
            folder.display()
        ))
    };
    if !folder.is_absolute() {
        return Err(cannot("it is not an absolute path".into()));
    }
    // Follow the links of the part that exists. A link that a job may replace would let it choose
    // where the server writes next.
    let mut real = PathBuf::new();
    for part in folder.components() {
        real.push(part);
        if is_link(&real) {
            if roots.iter().any(|root| root.writable && inside(&real, &root.path, IGNORE_CASE)) {
                return Err(cannot(format!("the job may change the link {}", real.display())));
            }
            real = fs::canonicalize(&real).map_err(|error| cannot(error.to_string()))?;
        } else if real.exists() {
            real = fs::canonicalize(&real)?;
        }
    }
    let shown = roots.iter().any(|root| inside(&real, &root.path, IGNORE_CASE));
    // The home folder is empty in the sandbox apart from the roots, and so are /tmp and /run on Linux.
    let covered = home.is_some_and(|home| real.starts_with(home))
        || (cfg!(target_os = "linux") && (real.starts_with("/tmp") || real.starts_with("/run")));
    if covered && !shown {
        return Ok(None);
    }
    // macOS denies a path by its name, whether it exists or not.
    if !real.exists() && !cfg!(target_os = "macos") {
        create_private(&real).map_err(|error| cannot(error.to_string()))?;
    }
    let kind = if real.is_file() { TargetKind::File } else { TargetKind::Folder };
    Ok(Some(Target { path: real, kind }))
}

/// The roots of one agent folder or file: read-only as a whole, with only the parts it may change
/// writable. A missing entry is created when it is a folder, and skipped when it is a file.
fn entry_roots(entry: &Entry, home: &Path, placed: &mut Placed) -> Result<Vec<Root>, SandboxError> {
    // A folder is created for the agent; a file is only shown when it exists.
    let create = entry.kind == TargetKind::Folder;
    let Some(path) = ensure_entry(&entry.path, entry.kind, create, home, placed)? else {
        return Ok(Vec::new());
    };
    let mut roots = Vec::new();
    match entry.write {
        Write::Nothing => roots.push(Root { path, kind: entry.kind, writable: false }),
        Write::AllExcept(except) => {
            roots.push(Root { path: path.clone(), kind: entry.kind, writable: true });
            for name in except {
                let kept = ensure_entry(&path.join(name), TargetKind::Folder, true, home, placed)?;
                roots.extend(kept.map(|kept| Root {
                    path: kept,
                    kind: TargetKind::Folder,
                    writable: false,
                }));
            }
        }
        Write::Parts(parts) => {
            roots.push(Root { path: path.clone(), kind: entry.kind, writable: false });
            for part in parts {
                let child = path.join(part.name);
                if let Some(child) = ensure_entry(&child, part.kind, part.create, home, placed)? {
                    roots.push(Root { path: child, kind: part.kind, writable: true });
                }
            }
        }
    }
    Ok(roots)
}

/// The read-only roots that protect a writable project: its configuration names, wherever they
/// are, and the git hooks and config. Missing top-level names are created empty first, so that the
/// job cannot create them itself.
fn project_protection(
    project: &Path,
    home: &Path,
    placed: &mut Placed,
) -> Result<Vec<Root>, SandboxError> {
    let mut roots = Vec::new();
    for name in PROTECTED_PROJECT_NAMES {
        // A missing name becomes an empty folder: git does not list an empty folder as untracked,
        // while an empty file would show up as a new file during every job. A name that exists
        // keeps its own kind.
        let path = project.join(name);
        // A link at a protected name is refused by `ensure_entry`, before anything is created.
        let kind = if path.is_file() { TargetKind::File } else { TargetKind::Folder };
        if let Some(path) = ensure_entry(&path, kind, true, project, placed)? {
            roots.push(Root { path, kind, writable: false });
        }
    }
    scan_nested(project, home, project, &mut roots, placed)?;
    let dot_git = project.join(".git");
    if is_real_dir(&dot_git) {
        roots.extend(git_tree_protection(&dot_git, project, home, placed)?);
    }
    Ok(roots)
}

/// The roots of a git folder and every git folder under it (submodules and worktrees). The folder
/// itself is bound onto itself, a mount point, so that it cannot be renamed; its hooks and configs are
/// read-only in each folder.
fn git_tree_protection(
    git: &Path,
    project: &Path,
    home: &Path,
    placed: &mut Placed,
) -> Result<Vec<Root>, SandboxError> {
    let mut roots =
        vec![Root { path: fs::canonicalize(git)?, kind: TargetKind::Folder, writable: true }];
    let mut below = Vec::new();
    git_folders_below(git, &mut below);
    for folder in std::iter::once(git.to_path_buf()).chain(below) {
        roots.extend(git_protection(&folder, project, home, placed)?);
    }
    Ok(roots)
}

/// Whether a path is a folder itself, not a link to one. Links are never followed for a root.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Whether a path is a symbolic link (a missing path is not one).
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Every git folder under a git folder: the submodules (`modules/*`, which may hold their own) and the
/// worktrees (`worktrees/*`).
fn git_folders_below(git: &Path, out: &mut Vec<PathBuf>) {
    for path in real_subfolders(&git.join("worktrees")) {
        out.push(path);
    }
    for path in real_subfolders(&git.join("modules")) {
        out.push(path.clone());
        deeper_submodules(&path, out);
    }
}

/// A submodule whose name has a slash (`libs/foo`) keeps its git folder deeper than `modules/<name>`.
/// Every folder below a module folder is searched; one with a `HEAD` file is a git folder, and its own
/// `modules` and `worktrees` are listed as well. Links are not followed, so this cannot loop.
fn deeper_submodules(folder: &Path, out: &mut Vec<PathBuf>) {
    for path in real_subfolders(folder) {
        if has_no_head_file(&path.join("HEAD")) {
            deeper_submodules(&path, out);
        } else {
            out.push(path.clone());
            git_folders_below(&path, out);
        }
    }
}

/// The folders directly inside `folder`, not following links. A link (or a missing folder) gives none.
fn real_subfolders(folder: &Path) -> Vec<PathBuf> {
    if !is_real_dir(folder) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    entries
        .flatten()
        // `DirEntry::file_type` does not follow links, unlike `Path::is_dir`.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect()
}

/// True when nothing is there or what is there is a link, so it is not a git folder's `HEAD` file.
fn has_no_head_file(path: &Path) -> bool {
    fs::symlink_metadata(path).map_or(true, |meta| meta.file_type().is_symlink() || !meta.is_file())
}

/// Looks for protected names below the project. Git folders and symlinks are not followed; a folder
/// that cannot be read is made read-only as a whole, so nothing hides in it.
fn scan_nested(
    project: &Path,
    home: &Path,
    dir: &Path,
    roots: &mut Vec<Root>,
    placed: &mut Placed,
) -> Result<(), SandboxError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) if dir != project => {
            roots.push(Root {
                path: fs::canonicalize(dir)?,
                kind: TargetKind::Folder,
                writable: false,
            });
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        if dir != project && name == ".git" {
            // A nested repository, submodule or worktree: its git folder is protected like the
            // project's own, and a `.git` file (which points elsewhere) is read-only.
            if file_type.is_dir() {
                roots.extend(git_tree_protection(&path, project, home, placed)?);
            } else {
                roots.push(Root {
                    path: fs::canonicalize(&path)?,
                    kind: TargetKind::File,
                    writable: false,
                });
            }
        } else if dir != project && PROTECTED_PROJECT_NAMES.contains(&name.as_ref()) {
            let kind = if file_type.is_dir() { TargetKind::Folder } else { TargetKind::File };
            roots.push(Root { path: fs::canonicalize(&path)?, kind, writable: false });
        } else if file_type.is_dir() {
            scan_nested(project, home, &path, roots, placed)?;
        }
    }
    Ok(())
}

/// The read-only roots of a git folder: its hooks and its config, which name programs that run.
fn git_protection(
    git: &Path,
    project: &Path,
    home: &Path,
    placed: &mut Placed,
) -> Result<Vec<Root>, SandboxError> {
    let mut roots = Vec::new();
    for part in PROTECTED_GIT_NAMES {
        if let Some(path) = ensure_entry(&git.join(part.name), part.kind, part.create, git, placed)?
        {
            roots.push(Root { path, kind: part.kind, writable: false });
        }
    }
    if is_real_dir(&git.join("hooks")) {
        hook_folder_links(&git.join("hooks"), project)?;
    }
    roots.extend(config_protection(
        project,
        home,
        &[git.join("config"), git.join("config.worktree")],
        placed,
    )?);
    Ok(roots)
}

/// What a git config names that git reads outside the sandbox when it commits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    /// `core.hooksPath`: a folder whose programs run as hooks.
    Hooks,
    /// `include.path` and `includeIf.*.path`: a file whose settings (hooks, more includes) take effect.
    Include,
}

/// How many includes deep a config may name files before the job is refused.
const CONFIG_DEPTH: usize = 8;

/// The read-only roots of the places that the given git config files name inside the project: the
/// hooks folder (`core.hooksPath`) and the included files, followed through their own includes. Git
/// runs them outside the sandbox, so a job must not change them. A link on the way to one is refused.
fn config_protection(
    project: &Path,
    home: &Path,
    files: &[PathBuf],
    placed: &mut Placed,
) -> Result<Vec<Root>, SandboxError> {
    let mut roots: Vec<Root> = Vec::new();
    let mut queue: Vec<(PathBuf, usize)> = files.iter().map(|file| (file.clone(), 0)).collect();
    let mut seen: Vec<PathBuf> = Vec::new();
    while let Some((file, depth)) = queue.pop() {
        if seen.contains(&file) || !file.is_file() {
            continue;
        }
        if depth > CONFIG_DEPTH {
            return Err(SandboxError::Refused(format!(
                "{} is included more than {CONFIG_DEPTH} files deep; flatten the includes, then start the job again",
                file.display()
            )));
        }
        seen.push(file.clone());
        let text = fs::read_to_string(&file)?;
        let file_folder = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        for (named, value) in config_names(&text) {
            let base = if named == Named::Hooks { project } else { file_folder.as_path() };
            let path = named_path(&value, base, home)?;
            let Some(root) = named_place(&path, named, project, placed)? else { continue };
            if named == Named::Include {
                queue.push((root.path.clone(), depth + 1));
            }
            if !roots.iter().any(|known| known.path == root.path) {
                roots.push(root);
            }
        }
    }
    Ok(roots)
}

/// The paths a git config names as hooks folders and includes. Values are read the way git reads them
/// for these keys: quotes and escapes are taken out, a comment ends a value, and a line that continues on
/// the next line (a backslash at its end) is joined with it.
fn config_names(text: &str) -> Vec<(Named, String)> {
    let mut lines = Vec::new();
    let mut logical = String::new();
    for raw in text.lines() {
        let trimmed = raw.trim_start();
        let comment = trimmed.starts_with('#') || trimmed.starts_with(';');
        logical.push_str(raw);
        if !comment && raw.ends_with('\\') {
            logical.pop();
            continue;
        }
        lines.push(std::mem::take(&mut logical));
    }
    let mut out = Vec::new();
    let mut section = String::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let name = header.split([']', ' ', '\t', '"']).next().unwrap_or("");
            section = name.to_ascii_lowercase();
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some((key, value)) => (key.trim(), unescape(value)),
            None => (line, String::new()),
        };
        let key = key.to_ascii_lowercase();
        if section == "core" && key == "hookspath" {
            out.push((Named::Hooks, value));
        } else if key == "path" && (section == "include" || section == "includeif") {
            out.push((Named::Include, value));
        }
    }
    out.retain(|(_, value)| !value.is_empty());
    out
}

/// A config value as git reads it: quotes are removed, the escapes are taken, and a comment ends it.
fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('b') => out.push('\u{8}'),
                Some(other) => out.push(other),
                None => break,
            },
            '#' | ';' if !quoted => break,
            other => out.push(other),
        }
    }
    out.trim().to_owned()
}

/// The path a config value names: `~/` is the home folder, a relative path is taken from `base`, and
/// the result is cleaned of `.` and `..` by its text (links are checked separately).
fn named_path(value: &str, base: &Path, home: &Path) -> Result<PathBuf, SandboxError> {
    if let Some(rest) = value.strip_prefix("~/") {
        return Ok(clean(&home.join(rest)));
    }
    if value.starts_with('~') {
        return Err(SandboxError::Refused(format!(
            "the git config names {value}, which is a home folder of another user; write the full path instead, then start the job again"
        )));
    }
    let path = Path::new(value);
    Ok(clean(&if path.is_absolute() { path.to_path_buf() } else { base.join(path) }))
}

fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The place a path really is: the longest part that exists is taken with its links resolved, the rest
/// is added as written.
fn real_location(path: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        if let Ok(real) = fs::canonicalize(&current) {
            return rest.iter().rev().fold(real, |mut real, part| {
                real.push(part);
                real
            });
        }
        match (current.file_name().map(|name| name.to_owned()), current.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                current = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// `path` written from the real folder `base`, when a folder above it leads there. A home folder that
/// is itself a link gives one place two names, and the checks for links below `base` need the real one.
fn written_below(base: &Path, path: &Path) -> PathBuf {
    if path.starts_with(base) {
        return path.to_path_buf();
    }
    path.ancestors()
        .filter(|above| fs::canonicalize(above).is_ok_and(|real| real == base))
        .last()
        .and_then(|above| path.strip_prefix(above).ok())
        .map_or_else(|| path.to_path_buf(), |rest| base.join(rest))
}

/// The read-only root of one named path inside the project. A path outside the project is not a root
/// unless a link in it leads into the project, and then the place it leads to is protected. A missing
/// hooks folder is made as an empty read-only folder; a missing included file is refused.
fn named_place(
    path: &Path,
    named: Named,
    project: &Path,
    placed: &mut Placed,
) -> Result<Option<Root>, SandboxError> {
    let path = &written_below(project, path);
    let lexically_inside = path.starts_with(project);
    if lexically_inside {
        refuse_links_below(project, path)?;
    }
    let real = real_location(path);
    let dangling = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
        && !path.exists();
    if !real.starts_with(project) {
        if dangling {
            return Err(link_refusal(path, "is a link that leads nowhere"));
        }
        return Ok(None);
    }
    if real == project {
        return Err(SandboxError::Refused(format!(
            "the git config names {}, which is the project folder itself; move the setting to a folder of its own inside the project, then start the job again",
            path.display()
        )));
    }
    if !path.exists() {
        if named == Named::Include || !lexically_inside || dangling {
            return Err(SandboxError::Refused(format!(
                "the git config names {}, which does not exist; create it or remove the line that names it, then start the job again",
                path.display()
            )));
        }
        let kept = ensure_entry(path, TargetKind::Folder, true, project, placed)?;
        return Ok(kept.map(|path| Root { path, kind: TargetKind::Folder, writable: false }));
    }
    if named == Named::Hooks && real.is_dir() {
        hook_folder_links(&real, project)?;
    }
    let kind = if real.is_dir() { TargetKind::Folder } else { TargetKind::File };
    Ok(Some(Root { path: real, kind, writable: false }))
}

/// A hooks folder may not hold a link into the project: the link's target would be writable by the job.
fn hook_folder_links(folder: &Path, project: &Path) -> Result<(), SandboxError> {
    let Ok(entries) = fs::read_dir(folder) else { return Ok(()) };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            continue;
        }
        let path = entry.path();
        let Ok(target) = fs::read_link(&path) else { continue };
        let target = if target.is_relative() { folder.join(target) } else { target };
        if real_location(&clean(&target)).starts_with(project) {
            return Err(link_refusal(
                &path,
                "is a link into the project, which a hooks folder may not hold",
            ));
        }
    }
    Ok(())
}

fn link_refusal(path: &Path, why: &str) -> SandboxError {
    SandboxError::Refused(format!(
        "{} {why}, and links are refused where git runs hooks or reads its config. Replace the link with a real file or folder, or remove it, then start the job again; the job is not started.",
        path.display()
    ))
}

/// The real path of an agent entry, created when it is missing and `create` is set. A missing file
/// that is not created gives None, and nothing is shown for it. A created entry, and any entry that
/// is asked for with `create`, is noted in `placed`.
fn ensure_entry(
    path: &Path,
    kind: TargetKind,
    create: bool,
    base: &Path,
    placed: &mut Placed,
) -> Result<Option<PathBuf>, SandboxError> {
    refuse_links_below(base, path)?;
    if !path.exists() && !create {
        return Ok(None);
    }
    // Every folder that is missing on the way is made too, and each one is noted as created.
    let missing = missing_chain(path);
    if !missing.is_empty() {
        match kind {
            TargetKind::Folder => fs::create_dir_all(path)?,
            TargetKind::File => fs::write(path, "")?,
        }
    }
    let real = fs::canonicalize(path)?;
    if create {
        placed.used.push(real.clone());
    }
    for made in missing {
        let made = fs::canonicalize(&made)?;
        placed.used.push(made.clone());
        placed.created.push(made);
    }
    Ok(Some(real))
}

/// Refuses a link on the way from `base` to `path`, `path` included. Only `symlink_metadata` is used,
/// which does not follow links, and nothing is created here: a link must never point a root or a
/// write outside the trusted `base`. A missing part ends the walk, as nothing below it can exist.
fn refuse_links_below(base: &Path, path: &Path) -> Result<(), SandboxError> {
    let rest = path.strip_prefix(base).map_err(|_| {
        SandboxError::Refused(format!("{} is not inside {}", path.display(), base.display()))
    })?;
    let mut current = base.to_path_buf();
    for part in rest.components() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(SandboxError::Refused(format!(
                    "{} is a link, and links are refused at the protected places of a project or an agent folder. Replace the link with a real file or folder, or remove it, then start the job again; the job is not started.",
                    current.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// The missing folders on the way to `path`, the path itself included, outermost first.
fn missing_chain(path: &Path) -> Vec<PathBuf> {
    let mut chain = Vec::new();
    let mut current = Some(path);
    while let Some(folder) = current.filter(|folder| !folder.exists()) {
        chain.push(folder.to_path_buf());
        current = folder.parent();
    }
    chain.reverse();
    chain
}

/// Refuses a project that is YukiOshi's data folder, or its `agents` folder or a place in it. The
/// project is shown to the job after the data folder is hidden, so the job would get the backend's
/// socket, its records and the sign-ins. `scratch` is where usage queries run, and it holds nothing.
/// Worktrees of jobs sit elsewhere in the data folder, so they stay allowed.
fn refuse_backend_project(project: &Path, backend: &Path) -> Result<(), SandboxError> {
    let agents = backend.join("agents");
    let agents = fs::canonicalize(&agents).unwrap_or(agents);
    let holds_agents =
        same_place(project, backend, IGNORE_CASE) || same_place(project, &agents, IGNORE_CASE);
    let in_agents = inside(project, &agents, IGNORE_CASE)
        && !inside(project, &agents.join("scratch"), IGNORE_CASE);
    if holds_agents || in_agents {
        return Err(SandboxError::Refused(format!(
            "the project {} is in YukiOshi's own data folder; use another folder",
            project.display()
        )));
    }
    Ok(())
}

/// The hidden target for a path, or None when there is nothing to hide. A missing path is created
/// only where a root or YukiOshi's own folders are, because a path outside them cannot be written
/// by the program (the home folder is read-only) and needs no folder now.
fn hidden_target(
    path: &Path,
    kind: TargetKind,
    roots: &[Root],
    own: &[&PathBuf],
    placed: &mut Placed,
) -> Result<Option<Target>, SandboxError> {
    if path.exists() {
        let real = fs::canonicalize(path)?;
        let kind = if real.is_dir() { TargetKind::Folder } else { TargetKind::File };
        return Ok(Some(Target { path: real, kind }));
    }
    // Only a writable root can get a new folder in it, so only there is a placeholder needed.
    let inside_writable =
        roots.iter().any(|root| root.writable && inside(path, &root.path, IGNORE_CASE))
            || own.iter().any(|folder| inside(path, folder, IGNORE_CASE));
    if !inside_writable || kind != TargetKind::Folder {
        return Ok(None);
    }
    let base = roots
        .iter()
        .find(|root| root.writable && inside(path, &root.path, IGNORE_CASE))
        .map(|root| root.path.as_path())
        .or_else(|| {
            own.iter()
                .find(|folder| inside(path, folder, IGNORE_CASE))
                .map(|folder| folder.as_path())
        });
    let Some(base) = base else { return Ok(None) };
    let real = ensure_entry(path, TargetKind::Folder, true, base, placed)?.unwrap_or_default();
    Ok(Some(Target { path: real, kind: TargetKind::Folder }))
}

/// A writable root inside a secret folder would be shown through it, so the job is refused. YukiOshi's
/// own folders are the exception: a worktree of a job sits inside the backend folder.
fn refuse_roots_in_secrets(
    roots: &[Root],
    hidden: &[Target],
    own: &[&PathBuf],
) -> Result<(), SandboxError> {
    for root in roots {
        for target in hidden {
            // A folder of YukiOshi's own may itself lie in a hidden one, such as the state folder:
            // a root inside it shows only that root.
            let ours = own.iter().any(|folder| {
                target.path == **folder
                    || (inside(&root.path, folder, IGNORE_CASE)
                        && inside(folder, &target.path, IGNORE_CASE))
            });
            if !ours && inside(&root.path, &target.path, IGNORE_CASE) {
                return Err(SandboxError::Refused(format!(
                    "{} is inside the protected folder {}; move the project or sign-in folder out of it",
                    root.path.display(),
                    target.path.display()
                )));
            }
        }
    }
    Ok(())
}

fn existing_file(path: &Path, what: &str) -> Result<PathBuf, SandboxError> {
    let real = fs::canonicalize(path).map_err(|error| {
        SandboxError::Refused(format!("{what} {} cannot be used: {error}", path.display()))
    })?;
    if real.is_dir() {
        return Err(SandboxError::Refused(format!("{what} {} is a folder", path.display())));
    }
    Ok(real)
}

fn existing_folder(path: &Path, what: &str) -> Result<PathBuf, SandboxError> {
    let real = fs::canonicalize(path).map_err(|error| {
        SandboxError::Refused(format!("{what} {} cannot be used: {error}", path.display()))
    })?;
    if !real.is_dir() {
        return Err(SandboxError::Refused(format!("{what} {} is not a folder", path.display())));
    }
    Ok(real)
}

/// A folder YukiOshi owns. It is created private (0700) when missing.
fn private_folder(path: &Path) -> Result<PathBuf, SandboxError> {
    if !path.exists() {
        create_private(path)?;
    }
    Ok(fs::canonicalize(path)?)
}

/// Makes a folder and its missing parents, private to the user.
pub(crate) fn create_private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// The git folder a worktree's `.git` file points to, and the common folder that holds the
/// objects and refs. Both are outside the project, so they are shown as roots of their own.
/// The git folders of a worktree's `.git` file, when git itself confirms them. Both directions must
/// hold: the folder's back link names this `.git` file, and its `commondir` names the repository whose
/// `worktrees/` folder it is in. The target accepted for a project is kept in the backend's folder, so
/// a later change of the `.git` file is refused instead of made writable.
fn git_folders(project: &Path, backend: &Path) -> Result<Vec<PathBuf>, SandboxError> {
    let dot_git = project.join(".git");
    if !dot_git.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&dot_git)?;
    let Some(target) = text.lines().find_map(|line| line.strip_prefix("gitdir: ")) else {
        return Err(SandboxError::Refused(format!("{} has no gitdir line", dot_git.display())));
    };
    let target = Path::new(target.trim());
    if target.is_relative() {
        refuse_links_below(project, &project.join(target))?;
    }
    // An absolute path skips the walk above, so it is checked as a whole: a link on the way would make
    // the writable folder a place that the .git file did not name.
    refuse_linked_path(&project.join(target), "the git folder")?;
    let gitdir = existing_folder(&project.join(target), "the git folder")?;
    // Git writes the back link when it makes the worktree. Without it, the folder is not this
    // project's, so it gets no writable access.
    let back = fs::read_to_string(gitdir.join("gitdir")).unwrap_or_default();
    let points_back = fs::canonicalize(back.trim()).ok() == fs::canonicalize(&dot_git).ok();
    if !points_back {
        return Err(SandboxError::Refused(format!(
            "the git folder {} does not point back to {}",
            gitdir.display(),
            dot_git.display()
        )));
    }
    let commondir = gitdir.join("commondir");
    if !commondir.is_file() {
        return Err(SandboxError::Refused(format!(
            "the git folder {} names no common folder",
            gitdir.display()
        )));
    }
    let common_text = fs::read_to_string(&commondir)?;
    let common_path = Path::new(common_text.trim());
    if common_path.is_relative() {
        refuse_links_below(&gitdir, &gitdir.join(common_path))?;
    }
    refuse_linked_path(&gitdir.join(common_path), "the common git folder")?;
    let common = existing_folder(&gitdir.join(common_path), "the common git folder")?;
    let under_common = gitdir.parent().and_then(|parent| fs::canonicalize(parent).ok());
    if under_common != Some(common.join("worktrees")) {
        return Err(SandboxError::Refused(format!(
            "the git folder {} is not in the worktrees of {}",
            gitdir.display(),
            common.display()
        )));
    }
    accept_once(project, &gitdir, backend)?;
    Ok(vec![gitdir, common])
}

/// Refuses a path that reaches its place through a link anywhere on the way, the absolute ones
/// included. The path is compared with its real place: the same text means no link was followed.
fn refuse_linked_path(path: &Path, what: &str) -> Result<(), SandboxError> {
    let real = fs::canonicalize(path).map_err(|error| {
        SandboxError::Refused(format!("{what} {} cannot be used: {error}", path.display()))
    })?;
    if real != clean(path) {
        return Err(SandboxError::Refused(format!(
            "{what} {} is reached through a link to {}, and a git folder named by a .git file is refused unless it is a real path; replace the link with a real folder or change the .git file, then start the job again; the job is not started.",
            path.display(),
            real.display()
        )));
    }
    Ok(())
}

/// Remembers the git folder accepted for a project, and refuses a different one later. The record is
/// in the backend's own folder, so a job cannot change it.
fn accept_once(project: &Path, gitdir: &Path, backend: &Path) -> Result<(), SandboxError> {
    let dir = backend.join("git-links");
    if !dir.exists() {
        create_private(&dir)?;
    }
    let record = dir.join(stable_name(project));
    let accepted = gitdir.display().to_string();
    match fs::read_to_string(&record) {
        Ok(known) if known.trim_end() == accepted => Ok(()),
        Ok(known) => Err(SandboxError::Refused(format!(
            "the .git file of {} names {}, but {} was accepted for it before; remove {} if the change is intended",
            project.display(),
            accepted,
            known.trim_end(),
            record.display()
        ))),
        Err(_) => {
            fs::write(&record, format!("{accepted}\n"))?;
            Ok(())
        }
    }
}

/// A file name for a path that does not change between versions of Rust (FNV-1a, 64 bit).
fn stable_name(path: &Path) -> String {
    let hash =
        path.as_os_str().as_encoded_bytes().iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{hash:016x}")
}

/// Claude's own configuration file, as a job sees it: the same file without the MCP server entries,
/// which hold the environment and the tokens of the user's servers. Jobs run the job tools' own servers
/// from their own configuration, so they do not need the user's. The copy is written in the backend's
/// own folder, private, and replaced at each start.
fn claude_config_copy(home: &Path, backend: &Path) -> Result<Vec<Replacement>, SandboxError> {
    let target = home.join(".claude.json");
    if !target.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&target)?;
    let mut value: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(map) = value.as_object_mut() {
        map.remove("mcpServers");
        if let Some(projects) = map.get_mut("projects").and_then(serde_json::Value::as_object_mut) {
            for project in projects.values_mut() {
                if let Some(project) = project.as_object_mut() {
                    project.remove("mcpServers");
                }
            }
        }
    }
    let dir = backend.join("claude-config");
    if !dir.exists() {
        create_private(&dir)?;
    }
    let copy = dir.join(format!("{}.json", stable_name(home)));
    let staged = copy.with_extension("json.tmp");
    fs::write(&staged, serde_json::to_string_pretty(&value).unwrap_or_default())?;
    fs::rename(&staged, &copy)?;
    Ok(vec![Replacement { source: copy, target }])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On Fedora Silverblue and many servers /home is a link.
    #[cfg(unix)]
    #[test]
    fn a_path_through_a_linked_home_folder_is_written_from_the_real_project() {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let project = base.join("home/project");
        fs::create_dir_all(project.join("real")).unwrap();
        std::os::unix::fs::symlink(base.join("home"), base.join("linked-home")).unwrap();
        std::os::unix::fs::symlink("real", project.join("link")).unwrap();

        let named = written_below(&project, &base.join("linked-home/project/link/hooks"));
        assert_eq!(named, project.join("link/hooks"));
        assert!(refuse_links_below(&project, &named).is_err(), "the link inside is refused");

        let outside = base.join("elsewhere/hooks");
        assert_eq!(written_below(&project, &outside), outside);
    }

    #[test]
    fn a_submodule_with_a_slash_in_its_name_is_listed_and_links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        let deep = git.join("modules/libs/foo");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, git.join("modules/libs/link")).unwrap();

        let mut out = Vec::new();
        git_folders_below(&git, &mut out);

        assert!(out.contains(&git.join("modules/libs")));
        assert!(
            out.contains(&deep),
            "submodule folder with a slash in its name is not listed: {out:?}"
        );
        assert!(!out.iter().any(|path| path.starts_with(&outside)), "a link was followed: {out:?}");
    }

    /// A project whose git folders are links to a folder outside gets no writable argument that
    /// resolves outside the project and the state folder: an older bubblewrap follows such a link.
    #[cfg(unix)]
    #[test]
    fn no_writable_argument_leads_outside_through_a_linked_git_folder() {
        let mut resolved = 0;
        for link in [".git", ".git/modules", ".git/modules/x", ".git/worktrees"] {
            let dir = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(dir.path()).unwrap();
            let project = root.join("project");
            let outside = root.join("outside");
            for folder in [&project, &outside, &root.join("home"), &root.join("jobs")] {
                fs::create_dir_all(folder).unwrap();
            }
            fs::write(outside.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            fs::create_dir_all(project.join(link).parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&outside, project.join(link)).unwrap();
            let layout = Layout {
                home: root.join("home"),
                backend: root.join("backend"),
                job_tools: root.join("jobs"),
            };
            let jail = Jail {
                agent: Agent::Claude,
                project: project.clone(),
                access: Access::Project,
                network: Network::Full,
                endpoint: None,
                relay: None,
            };
            let profile = match resolve(&layout, &jail, &Homes::default(), &mut Placed::default()) {
                Ok(profile) => profile,
                // A refused job writes nothing. A linked `.git` itself is always refused.
                Err(SandboxError::Refused(_)) => continue,
                Err(error) => panic!("{link}: {error}"),
            };
            assert_ne!(link, ".git", "a linked .git was not refused");
            resolved += 1;
            let leads_outside =
                |path: &Path| fs::canonicalize(path).is_ok_and(|real| real.starts_with(&outside));
            for path in profile.roots.iter().filter(|root| root.writable).map(|root| &root.path) {
                assert!(!leads_outside(path), "{link}: {} is writable", path.display());
            }
            #[cfg(target_os = "linux")]
            for pair in crate::linux::arguments(&profile).windows(2) {
                if ["--bind", "--bind-try", "--dev-bind"].iter().any(|flag| pair[0] == *flag) {
                    assert!(!leads_outside(Path::new(&pair[1])), "{link}: {:?}", pair);
                }
            }
            let rules = crate::seatbelt::rules(&profile);
            let writes = rules.lines().filter(|line| line.contains("(allow file-write"));
            let outside_text = outside.display().to_string();
            for line in writes {
                assert!(!line.contains(&outside_text), "{link}: {line}");
            }
        }
        assert!(resolved > 0, "no case reached the arguments");
    }

    #[test]
    fn a_project_that_is_the_data_folder_or_in_its_agents_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let data = root.join("data");
        for folder in ["home", "data/agents/jobs", "data/agents/scratch", "data/agent-worktrees/w"]
        {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let layout =
            Layout { home: root.join("home"), backend: data.clone(), job_tools: root.join("jobs") };
        let allowed = |project: &str| {
            let jail = Jail {
                agent: Agent::Claude,
                project: data.join(project),
                access: Access::ReadOnly,
                network: Network::Full,
                endpoint: None,
                relay: None,
            };
            resolve(&layout, &jail, &Homes::default(), &mut Placed::default()).is_ok()
        };
        for project in ["", "agents", "agents/jobs"] {
            assert!(!allowed(project), "{project:?}");
        }
        for project in ["agents/scratch", "agent-worktrees/w"] {
            assert!(allowed(project), "{project:?}");
        }
    }

    /// The refusal names the link and says how to get the job started again.
    #[cfg(unix)]
    #[test]
    fn a_linked_git_folder_is_refused_with_the_path_and_the_way_out() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, project.join(".git")).unwrap();

        let error = refuse_links_below(&project, &project.join(".git"))
            .expect_err("a linked .git must be refused");
        let SandboxError::Refused(message) = error else {
            panic!("refused as a plain message, not {error:?}");
        };
        assert!(message.contains(&project.join(".git").display().to_string()), "{message}");
        assert!(message.contains("Replace the link"), "{message}");
        assert!(message.contains("remove it"), "{message}");
        assert!(message.contains("start the job again"), "{message}");
    }

    /// A repository and a worktree of it, both real folders outside `project`. The worktree's back link
    /// names the project's `.git` file, and its `commondir` names the common folder, so git itself would
    /// accept them. The project's own `link` folder points at the common folder.
    #[cfg(unix)]
    fn worktree_fixture(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let project = root.join("project");
        let common = root.join("common");
        let gitdir = common.join("worktrees/wt");
        let backend = root.join("backend");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&gitdir).unwrap();
        fs::create_dir_all(&backend).unwrap();
        fs::write(gitdir.join("gitdir"), format!("{}\n", project.join(".git").display())).unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        fs::write(project.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        std::os::unix::fs::symlink(&common, project.join("link")).unwrap();
        (project, common, gitdir, backend)
    }

    /// A real worktree is accepted, and its folders are the real ones outside the project.
    #[cfg(unix)]
    #[test]
    fn a_worktree_with_real_folders_is_still_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let (project, common, gitdir, backend) = worktree_fixture(&root);

        let folders = git_folders(&project, &backend).expect("a real worktree is accepted");

        assert_eq!(folders, vec![gitdir, common]);
    }

    /// An absolute `gitdir:` that runs through a link inside the project names another place than the
    /// link's text: its target must not become a writable root.
    #[cfg(unix)]
    #[test]
    fn an_absolute_gitdir_through_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let (project, _common, _gitdir, backend) = worktree_fixture(&root);
        fs::write(
            project.join(".git"),
            format!("gitdir: {}/link/worktrees/wt\n", project.display()),
        )
        .unwrap();

        let error = git_folders(&project, &backend)
            .expect_err("a gitdir through a link must not be made writable");
        let SandboxError::Refused(message) = error else { panic!("not a refusal: {error:?}") };
        assert!(message.contains("through a link"), "{message}");
    }

    /// The same for an absolute `commondir` that runs through a link: the common folder is writable.
    #[cfg(unix)]
    #[test]
    fn an_absolute_commondir_through_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let (project, _common, gitdir, backend) = worktree_fixture(&root);
        fs::write(gitdir.join("commondir"), format!("{}/link\n", project.display())).unwrap();

        let error = git_folders(&project, &backend)
            .expect_err("a commondir through a link must not be made writable");
        let SandboxError::Refused(message) = error else { panic!("not a refusal: {error:?}") };
        assert!(message.contains("through a link"), "{message}");
    }

    #[test]
    fn letter_case_counts_only_when_the_flag_says_so() {
        assert!(inside(Path::new(r"C:\Users\ME\x"), Path::new(r"c:\users\me"), true));
        assert!(!inside(Path::new(r"C:\Users\ME\x"), Path::new(r"c:\users\me"), false));
        assert!(same_place(Path::new(r"C:\Job"), Path::new(r"c:\job"), true));
        assert!(!same_place(Path::new(r"C:\Job"), Path::new(r"c:\job"), false));
    }
}
