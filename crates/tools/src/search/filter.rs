//! Keeps protected files out of search results. The permission rules judge the path as it was typed; a search
//! result is judged twice: where it sits under the search root, and where that place really lands on disk.

use crate::host::Host;
use crate::workspace::{Workspace, contains, real_target, relative};
use std::path::{Path, PathBuf};

/// The protected-place check for the results below one search root.
pub(crate) struct Visible<'a> {
    host: &'a dyn Host,
    root: PathBuf,
    real_root: PathBuf,
    folders: Vec<PathBuf>,
    real_folders: Vec<PathBuf>,
    /// True when the root and its folders have no links on the way, so both checks would judge the same path.
    same_place: bool,
}

impl<'a> Visible<'a> {
    /// The folders a path is judged from: the worktree, when there is one, and the project directory.
    pub(crate) fn new(host: &'a dyn Host, workspace: &Workspace, root: &Path) -> Self {
        let folders: Vec<PathBuf> = if workspace.worktree.parent().is_none() {
            vec![workspace.location.clone()]
        } else {
            vec![workspace.worktree.clone(), workspace.location.clone()]
        };
        let real_folders: Vec<PathBuf> = folders.iter().map(|folder| real_or(folder)).collect();
        let real_root = real_or(root);
        let same_place = real_root == root && real_folders == folders;
        Self { host, root: root.to_path_buf(), real_root, folders, real_folders, same_place }
    }

    /// Whether a result, given relative to the search root, may be shown.
    pub(crate) fn allows(&self, entry: &str) -> bool {
        let written = self.root.join(entry);
        if refusal(&written, &self.folders, self.host).is_some() {
            return false;
        }
        if self.same_place {
            return true;
        }
        let landed = self.real_root.join(entry);
        refusal(&landed, &self.real_folders, self.host).is_none()
    }
}

/// The real path of a place, or the place itself when it has no real path (a link loop).
fn real_or(path: &Path) -> PathBuf {
    real_target(path).unwrap_or_else(|| path.to_path_buf())
}

/// The reason a path may not be shown. Inside one of the folders it is judged relative to that folder.
fn refusal(absolute: &Path, folders: &[PathBuf], host: &dyn Host) -> Option<String> {
    match folders.iter().find(|folder| contains(folder, absolute)) {
        Some(folder) => host.protected_reason(&relative(folder, absolute)),
        None => host.protected_reason(absolute),
    }
}
