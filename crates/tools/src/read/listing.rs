//! Directory listings: directories first, then names in the order `localeCompare` gives, one page at a time.

use super::Page;
use super::text::MAX_READ_LINES;
use crate::collate;
use std::io;
use std::path::{MAIN_SEPARATOR, Path};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DirectoryPage {
    pub entries: Vec<String>,
    /// The entry to continue from; absent when the listing reaches the last entry.
    pub next: Option<u64>,
}

/// Lists a page of a folder. Named pipes, sockets and devices are left out, as the model cannot use them.
pub fn read_directory(path: &Path, page: Page) -> io::Result<DirectoryPage> {
    let mut visible = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let Ok(kind) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() {
            visible.push((format!("{name}{MAIN_SEPARATOR}"), true));
        } else if kind.is_file() || kind.is_symlink() {
            visible.push((name, false));
        }
    }
    visible.sort_by(|left, right| {
        right.1.cmp(&left.1).then_with(|| collate::compare(&left.0, &right.0))
    });
    Ok(select(visible.into_iter().map(|(name, _)| name).collect(), page))
}

/// The page of a sorted listing: `offset` is 1-based and an offset of zero reads like one.
fn select(names: Vec<String>, page: Page) -> DirectoryPage {
    let offset = match page.offset {
        None | Some(0) => 1,
        Some(value) => value.max(1) as u64,
    };
    let limit = page.limit.map_or(MAX_READ_LINES, |limit| limit.min(MAX_READ_LINES));
    let first = usize::try_from(offset - 1).unwrap_or(usize::MAX);
    let total = names.len();
    let entries: Vec<String> =
        names.into_iter().skip(first).take(usize::try_from(limit).unwrap_or(usize::MAX)).collect();
    let next = (first.saturating_add(entries.len()) < total).then(|| offset + entries.len() as u64);
    DirectoryPage { entries, next }
}
