//! Ignore rules per folder. Every folder's own rules apply to everything below it, and a deeper rule, including a
//! negation, overrides a shallower one. A folder excluded by any rule is excluded for everything below it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::error::{Error, Result};
use crate::git_excludes::GitExcludes;
use crate::paths::{is_missing, is_unreadable};

/// The ignore files read from every folder on the way to a path.
pub const IGNORE_FILE_NAMES: [&str; 4] =
    [".gitignore", ".opencodeignore", ".yukioshiignore", ".kilocodeignore"];

/// Called with the path of each file or folder left out because the person may not read it.
pub type SkipListener<'a> = &'a dyn Fn(&str);

pub struct FolderRules<'a> {
    root: PathBuf,
    git: GitExcludes,
    excluded: Gitignore,
    /// Rules per folder (relative, "" for the root). `None` means the folder has no ignore files.
    cache: RefCell<HashMap<String, Option<Gitignore>>>,
    on_skip: SkipListener<'a>,
}

impl<'a> FolderRules<'a> {
    pub fn new(root: &Path, git: GitExcludes, on_skip: SkipListener<'a>) -> Result<Self> {
        let lines = git
            .patterns
            .iter()
            .flat_map(|text| text.split('\n'))
            .map(|line| line.trim_end_matches('\r'));
        let excluded = build_matcher(lines).map_err(Error::IgnoreRule)?;
        Ok(Self {
            root: root.to_path_buf(),
            git,
            excluded,
            cache: RefCell::new(HashMap::new()),
            on_skip,
        })
    }

    /// True when the path, relative to the workspace root, is excluded by any folder on the way to it.
    pub fn is_excluded(&self, rel: &str, is_dir: bool) -> Result<bool> {
        let parts: Vec<&str> = rel.split('/').collect();
        for depth in 1..parts.len() {
            if self.decide(&parts[..depth], true)? {
                return Ok(true);
            }
        }
        self.decide(&parts, is_dir)
    }

    fn decide(&self, parts: &[&str], is_dir: bool) -> Result<bool> {
        let full = format!("{}{}", self.git.prefix, parts.join("/"));
        let mut ignored = self.excluded.matched(&full, is_dir).is_ignore();
        for base in 0..parts.len() {
            let folder = parts[..base].join("/");
            let rel = parts[base..].join("/");
            if let Some(verdict) = self.folder_verdict(&folder, &rel, is_dir)? {
                ignored = verdict;
            }
        }
        Ok(ignored)
    }

    /// `Some(true)` when this folder's rules ignore the path, `Some(false)` when they re-include it, `None` when no rule matches.
    fn folder_verdict(&self, folder: &str, rel: &str, is_dir: bool) -> Result<Option<bool>> {
        self.ensure_loaded(folder)?;
        let cache = self.cache.borrow();
        let Some(Some(rules)) = cache.get(folder) else {
            return Ok(None);
        };
        Ok(match rules.matched(rel, is_dir) {
            Match::Ignore(_) => Some(true),
            Match::Whitelist(_) => Some(false),
            Match::None => None,
        })
    }

    fn ensure_loaded(&self, folder: &str) -> Result<()> {
        if self.cache.borrow().contains_key(folder) {
            return Ok(());
        }
        let loaded = self.load(folder)?;
        self.cache.borrow_mut().insert(folder.to_string(), loaded);
        Ok(())
    }

    /// Reads the ignore files of one folder. An unreadable subfolder is left out entirely, because its rules are unknown.
    fn load(&self, folder: &str) -> Result<Option<Gitignore>> {
        let dir = if folder.is_empty() { self.root.clone() } else { self.root.join(folder) };
        let mut lines = Vec::new();
        let mut found = false;
        for name in IGNORE_FILE_NAMES {
            match read_text_if_present(&dir.join(name)) {
                Ok(Some(text)) => {
                    found = true;
                    lines.extend(
                        text.split('\n').map(|line| line.trim_end_matches('\r').to_string()),
                    );
                }
                Ok(None) => {}
                Err(Error::Io { ref source, .. })
                    if is_unreadable(source) && !folder.is_empty() =>
                {
                    return Ok(self.leave_out(folder));
                }
                Err(error) => return Err(error),
            }
        }
        if !found {
            return Ok(None);
        }
        match build_matcher(lines.iter().map(String::as_str)) {
            Ok(matcher) => Ok(Some(matcher)),
            Err(_) => Ok(self.leave_out(folder)),
        }
    }

    fn leave_out(&self, folder: &str) -> Option<Gitignore> {
        (self.on_skip)(folder);
        build_matcher(["*"]).ok()
    }
}

/// Builds one matcher from rule lines; later lines override earlier ones, as in a .gitignore file.
/// Matching ignores case, as the TypeScript `ignore` package does by default. Git itself is case-sensitive on Linux,
/// so this ignores a few more files there; a file left out is never a file read by mistake.
/// A line that cannot be compiled matches nothing, and the other lines still count, as in the TypeScript package.
/// Braces are literal there, so they are escaped before the line is compiled.
fn build_matcher<'s>(
    lines: impl IntoIterator<Item = &'s str>,
) -> std::result::Result<Gitignore, String> {
    let mut builder = GitignoreBuilder::new("");
    builder.case_insensitive(true).map_err(|error| error.to_string())?;
    for line in lines {
        // A bare "!" re-includes every path in the TypeScript package, so it becomes the equivalent "!*".
        let line = if line.trim_end_matches(' ') == "!" { "!*" } else { line };
        let escaped = line.replace('{', "\\{").replace('}', "\\}");
        // Rejected lines are skipped on purpose; see the doc comment above.
        let _ = builder.add_line(None, &escaped);
    }
    builder.build().map_err(|error| error.to_string())
}

/// A missing ignore file is normal; any other read failure is an error, not an empty rule set.
fn read_text_if_present(file: &Path) -> Result<Option<String>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(source) if is_missing(&source) => Ok(None),
        Err(source) => Err(Error::Io { path: file.to_path_buf(), source }),
    }
}
