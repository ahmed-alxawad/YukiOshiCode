//! Helpers shared by the ported tests: temporary folders and a git environment that never reads the real home folder.

#![allow(dead_code)]

pub mod engine_fakes;
pub mod fake_http;
pub mod fake_qdrant;

use std::fs;
use std::path::{Path, PathBuf};

use yukioshi_search::git_excludes::GitEnv;

/// A project folder and a separate home folder, both temporary, so git's global rules are under the test's control.
pub struct Sandbox {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
        yukioshi_search::net::refuse_remote_hosts();
        let dir = tempfile::tempdir().expect("temporary folder");
        // The fake home is the sandbox folder, an ancestor of the project: the search for a git repository stops there.
        let home = dir.path().to_path_buf();
        let root = home.join("project");
        fs::create_dir_all(&root).expect("project folder");
        Self { _dir: dir, root, home }
    }

    pub fn env(&self) -> GitEnv {
        GitEnv { home: self.home.clone(), xdg_config_home: None, git_config_global: None }
    }

    pub fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        write_at(&self.root, rel, content);
    }

    /// Writes a file in the fake home folder, for git's user-level rules.
    pub fn write_home(&self, rel: &str, content: impl AsRef<[u8]>) {
        write_at(&self.home, rel, content);
    }
}

pub fn write_at(base: &Path, rel: &str, content: impl AsRef<[u8]>) {
    let target = base.join(rel);
    fs::create_dir_all(target.parent().expect("parent folder")).expect("folder");
    fs::write(target, content).expect("file");
}
