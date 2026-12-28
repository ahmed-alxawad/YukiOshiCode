//! Where a path the model typed really points, and which approval it needs.
//!
//! A path inside the project needs no extra approval. Anything else, including a link inside the project
//! that leads out of it, needs `external_directory` first, and a link loop is refused.

use crate::host::{Ask, Context, Host};
use crate::output::ToolError;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// As many links as the kernel follows before it gives up.
const MAX_LINK_HOPS: u32 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct External {
    pub directory: PathBuf,
    pub resource: String,
    pub save: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub absolute: PathBuf,
    /// Relative to the working directory inside the project, absolute outside it. Always with `/`.
    pub resource: String,
    pub external: Option<External>,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    /// The session's working directory; relative paths start here.
    pub cwd: PathBuf,
    /// The directory the project was opened in.
    pub location: PathBuf,
    /// The project's worktree; the file system root when there is none.
    pub worktree: PathBuf,
    pub home: PathBuf,
}

impl Workspace {
    /// The absolute, lexically clean path for what the model typed.
    pub fn absolute(&self, input: &str) -> Result<PathBuf, ToolError> {
        let typed = if cfg!(windows) { windows_path(input) } else { input.to_owned() };
        let home_relative = typed
            .strip_prefix("~/")
            .or_else(|| if cfg!(windows) { typed.strip_prefix("~\\") } else { None });
        let path = if typed == "~" {
            self.home.clone()
        } else if let Some(rest) = home_relative {
            self.home.join(rest.trim_start_matches(['/', '\\']))
        } else {
            self.cwd.join(&typed)
        };
        let clean = normalize(&path);
        // A drive-relative Windows path such as `C:file` stays relative and names no certain place.
        if !clean.is_absolute() {
            return Err(ToolError::new(format!("Path is not absolute: {input}")));
        }
        Ok(clean)
    }

    /// The folders a path is judged from: the worktree, when there is one, and the project directory.
    fn roots(&self) -> Vec<&Path> {
        if self.worktree.parent().is_none() {
            vec![&self.location]
        } else {
            vec![&self.worktree, &self.location]
        }
    }

    /// Why a path may not be touched, by its text and by the place its links lead to, and that place.
    fn inspect(&self, absolute: &Path, host: &dyn Host) -> Result<PathBuf, ToolError> {
        let roots: Vec<PathBuf> = self.roots().into_iter().map(Path::to_path_buf).collect();
        if let Some(reason) = refusal(absolute, &roots, host) {
            return Err(ToolError::new(reason));
        }
        let Some(real) = real_target(absolute) else {
            return Err(ToolError::new(format!(
                "refusing to follow a link loop: {}",
                absolute.display()
            )));
        };
        if real != absolute {
            let real_roots: Vec<PathBuf> = roots
                .iter()
                .map(|root| real_target(root).unwrap_or_else(|| root.clone()))
                .collect();
            if let Some(reason) = refusal(&real, &real_roots, host) {
                return Err(ToolError::new(reason));
            }
        }
        Ok(real)
    }

    /// Whether a link leads from inside the project to a place outside it.
    fn leaves(&self, absolute: &Path, real: &Path) -> bool {
        let mut folders = self.roots();
        folders.push(&self.cwd);
        real != absolute
            && !folders.iter().any(|folder| {
                contains(&real_target(folder).unwrap_or_else(|| folder.to_path_buf()), real)
            })
    }

    pub fn resolve(
        &self,
        input: &str,
        kind: Option<Kind>,
        host: &dyn Host,
    ) -> Result<Target, ToolError> {
        let absolute = self.absolute(input)?;
        let real = self.inspect(&absolute, host)?;
        let internal = contains(&self.cwd, &absolute)
            || (self.worktree.parent().is_some() && contains(&self.worktree, &absolute));
        if internal {
            let relative = slash(&relative(&self.cwd, &absolute));
            let resource =
                if relative.is_empty() { ".".to_owned() } else { escape_reserved(relative) };
            let external = self.leaves(&absolute, &real).then(|| boundary(&real, kind));
            return Ok(Target { absolute, resource, external });
        }
        let resource = slash(&absolute);
        let external = Some(boundary(&absolute, kind));
        Ok(Target { absolute, resource, external })
    }
}

/// Asks once for every folder outside the project that the targets reach.
pub fn authorize_external(context: &Context<'_>, targets: &[&Target]) -> Result<(), ToolError> {
    let mut seen: Vec<&External> = Vec::new();
    for external in targets.iter().filter_map(|target| target.external.as_ref()) {
        if !seen.iter().any(|item| item.resource == external.resource) {
            seen.push(external);
        }
    }
    if seen.is_empty() {
        return Ok(());
    }
    context.permissions.assert(&Ask {
        action: "external_directory",
        resources: seen.iter().map(|item| item.resource.clone()).collect(),
        save: seen.iter().map(|item| item.save.clone()).collect(),
        metadata: None,
    })?;
    Ok(())
}

/// Resolves a path and obtains the approvals to read it. `sibling_of` is a target already approved in the
/// same call: a file beside it shares its folder approval but not its read rules.
pub fn authorize_read(
    context: &Context<'_>,
    input: &str,
    sibling_of: Option<&Target>,
) -> Result<Target, ToolError> {
    let kind = sibling_of.map(|_| Kind::File);
    let target = context.workspace.resolve(input, kind, context.host)?;
    let sibling =
        sibling_of.is_some_and(|other| other.absolute.parent() == target.absolute.parent());
    if !sibling {
        authorize_external(context, &[&target])?;
    }
    context.permissions.assert(&Ask {
        action: "read",
        resources: vec![target.resource.clone()],
        save: vec!["*".to_owned()],
        metadata: None,
    })?;
    Ok(target)
}

fn boundary(path: &Path, kind: Option<Kind>) -> External {
    let is_directory = match kind {
        Some(kind) => kind == Kind::Directory,
        None => path.is_dir(),
    };
    let directory = if is_directory { path } else { path.parent().unwrap_or(path) };
    let resource = slash(&directory.join("*"));
    let root = directory
        .ancestors()
        .find(|folder| folder.join(".git").exists() || folder.join(".hg").exists());
    let save = root.map_or_else(|| resource.clone(), |root| slash(&root.join("*")));
    External { directory: directory.to_path_buf(), resource, save }
}

fn refusal(absolute: &Path, roots: &[PathBuf], host: &dyn Host) -> Option<String> {
    match roots.iter().find(|root| contains(root, absolute)) {
        Some(root) => host.protected_reason(&relative(root, absolute)),
        None => host.protected_reason(absolute),
    }
}

/// Removes `.` and `..` by the text alone, as `path.resolve` does.
pub fn normalize(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other.as_os_str()),
        }
    }
    clean
}

/// Git Bash, Cygwin and WSL spellings of a drive, as Windows paths.
pub fn windows_path(input: &str) -> String {
    let Some(rest) = input.strip_prefix('/') else {
        return input.to_owned();
    };
    let rest = rest.strip_prefix("cygdrive/").or_else(|| rest.strip_prefix("mnt/")).unwrap_or(rest);
    let mut chars = rest.chars();
    let Some(drive) = chars.next().filter(char::is_ascii_alphabetic) else {
        return input.to_owned();
    };
    let after = chars.as_str();
    let after = after.strip_prefix(':').unwrap_or(after);
    if after.is_empty() || after.starts_with('/') || after.starts_with('\\') {
        format!("{}:/{}", drive.to_ascii_uppercase(), after.get(1..).unwrap_or(""))
    } else {
        input.to_owned()
    }
}

fn same_part(left: &Component<'_>, right: &Component<'_>) -> bool {
    if cfg!(windows) {
        left.as_os_str().to_string_lossy().to_lowercase()
            == right.as_os_str().to_string_lossy().to_lowercase()
    } else {
        left == right
    }
}

/// Whether `child` is `parent` or lies below it. Both must be clean absolute paths.
pub fn contains(parent: &Path, child: &Path) -> bool {
    let mut below = child.components();
    parent.components().all(|part| below.next().is_some_and(|other| same_part(&part, &other)))
}

/// The path from `from` to `to`, going up where needed.
pub fn relative(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let shared = from.iter().zip(&to).take_while(|(left, right)| same_part(left, right)).count();
    if shared == 0 {
        return to.iter().collect();
    }
    let mut result: PathBuf = from[shared..].iter().map(|_| "..").collect();
    result.extend(&to[shared..]);
    result
}

/// The path as a model and the permission rules see it.
pub fn slash(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() }
}

/// A local folder named like another environment (`local:`, `wrk_...:`) must not read as one.
fn escape_reserved(relative: String) -> String {
    let reserved = relative
        .split_once(':')
        .is_some_and(|(name, _)| name == "local" || name.starts_with("wrk_"));
    if reserved { format!("./{relative}") } else { relative }
}

/// The real path of the deepest existing ancestor with the missing rest put back. A link whose target does
/// not exist yet is followed too, since writing through it creates the target. `None` for a link loop.
pub fn real_target(target: &Path) -> Option<PathBuf> {
    follow(target, 0)
}

fn follow(target: &Path, hops: u32) -> Option<PathBuf> {
    if hops > MAX_LINK_HOPS {
        return None;
    }
    let target = normalize(target);
    let mut missing: Vec<OsString> = Vec::new();
    let mut current = target.clone();
    loop {
        if let Ok(real) = std::fs::canonicalize(&current) {
            let mut real = plain(real);
            real.extend(missing.iter().rev());
            return Some(real);
        }
        let Some(parent) = current.parent().map(Path::to_path_buf) else {
            return Some(target);
        };
        if let Ok(link) = std::fs::read_link(&current) {
            let mut next = follow(&parent, hops + 1)?.join(link);
            next.extend(missing.iter().rev());
            return follow(&next, hops + 1);
        }
        missing.push(current.file_name()?.to_os_string());
        current = parent;
    }
}

/// Windows returns `\\?\C:\...` from canonicalize, which would never match a typed path.
fn plain(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None => text.strip_prefix(r"\\?\").map_or_else(|| path.clone(), PathBuf::from),
    }
}
