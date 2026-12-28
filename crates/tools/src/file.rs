//! Reading and writing file text the way the tools promise it: a byte order mark is kept, text that is not
//! UTF-8 is never rewritten, and nothing is written over a file that changed while a question was open.

use crate::output::ToolError;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

const BOM: char = '\u{feff}';

pub const INVALID_UTF8: &str = "file is not valid UTF-8. It was left unchanged because rewriting it as text would replace every byte that is not UTF-8 with U+FFFD; change it with a tool that preserves its bytes, or convert it to UTF-8 first";

/// Splits leading byte order marks from the text.
pub fn split_bom(text: &str) -> (bool, &str) {
    let stripped = text.trim_start_matches(BOM);
    (stripped.len() != text.len(), stripped)
}

pub fn join_bom(text: &str, bom: bool) -> String {
    let (_, stripped) = split_bom(text);
    if bom { format!("{BOM}{stripped}") } else { stripped.to_owned() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub bom: bool,
    pub text: String,
}

/// Decodes like `TextDecoder`: bytes that are not UTF-8 become U+FFFD.
pub fn decode(bytes: &[u8]) -> Text {
    let all = String::from_utf8_lossy(bytes);
    let (bom, text) = split_bom(&all);
    Text { bom, text: text.to_owned() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Missing,
    File,
    Directory,
    Symlink,
    Other,
}

/// What a tool showed before asking, compared again just before the write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub kind: EntryKind,
    pub link: Option<PathBuf>,
    pub digest: Option<[u8; 32]>,
}

pub fn digest(text: &Text) -> [u8; 32] {
    Sha256::digest(join_bom(&text.text, text.bom).as_bytes()).into()
}

/// Nothing is there, also when a parent in the path is a file, as TypeScript counts it.
fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// The path's own state, without following a link and without reading content.
pub fn entry_of(path: &Path) -> io::Result<State> {
    let kind = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => EntryKind::Symlink,
        Ok(meta) if meta.is_dir() => EntryKind::Directory,
        Ok(meta) if meta.is_file() => EntryKind::File,
        Ok(_) => EntryKind::Other,
        Err(error) if is_missing(&error) => EntryKind::Missing,
        Err(error) => return Err(error),
    };
    let link = (kind == EntryKind::Symlink).then(|| std::fs::canonicalize(path).ok()).flatten();
    Ok(State { kind, link, digest: None })
}

/// The text of a file, or `None` when there is no file. A named pipe or device is refused, since reading it
/// could wait for ever.
pub fn read_optional_text(path: &Path) -> io::Result<Option<Text>> {
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_file() => Err(io::Error::other("not a regular file")),
        Ok(_) => std::fs::read(path).map(|bytes| Some(decode(&bytes))),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Fails, so that nothing is written, when the file is no longer as `shown`.
pub fn verify(path: &Path, resource: &str, shown: &State) -> Result<(), ToolError> {
    let unreadable = |_| {
        ToolError::new(format!(
            "The file could not be read again before writing, so nothing was written. Path: {resource}"
        ))
    };
    let mut now = entry_of(path).map_err(unreadable)?;
    if shown.digest.is_some() && matches!(now.kind, EntryKind::File | EntryKind::Symlink) {
        now.digest = read_optional_text(path).map_err(unreadable)?.as_ref().map(digest);
    }
    let same = shown.kind == now.kind
        && shown.link == now.link
        && (shown.digest.is_none() || shown.digest == now.digest);
    if same {
        return Ok(());
    }
    Err(ToolError::new(format!(
        "The file changed while the question was open, read it again. Path: {resource}"
    )))
}

/// Writes bytes, creating missing parent folders.
pub fn write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|meta| !meta.is_file()) {
        return Err(io::Error::other("not a regular file"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    pub existed: bool,
    pub bom: bool,
}

/// Writes text, keeping an existing UTF-8 byte order mark and never writing two.
pub fn write_text_preserving_bom(path: &Path, content: &str) -> io::Result<Written> {
    let current = read_optional_text(path)?;
    let (next_bom, text) = split_bom(content);
    let bom = current.as_ref().is_some_and(|text| text.bom) || next_bom;
    write_bytes(path, join_bom(text, bom).as_bytes())?;
    Ok(Written { existed: current.is_some(), bom })
}

static LOCKED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
static RELEASED: Condvar = Condvar::new();

/// Holds the files of one change, so that two tool calls cannot interleave on a file.
#[derive(Debug)]
pub struct FileLock(Vec<PathBuf>);

/// Takes all the files at once, which cannot deadlock.
pub fn lock(paths: &[&Path]) -> FileLock {
    let mut wanted: Vec<PathBuf> = paths
        .iter()
        .map(|path| crate::workspace::real_target(path).unwrap_or_else(|| path.to_path_buf()))
        .collect();
    wanted.sort();
    wanted.dedup();
    let mut held = LOCKED.lock().unwrap_or_else(PoisonError::into_inner);
    while wanted.iter().any(|path| held.get_or_insert_default().contains(path)) {
        held = RELEASED.wait(held).unwrap_or_else(PoisonError::into_inner);
    }
    held.get_or_insert_default().extend(wanted.iter().cloned());
    FileLock(wanted)
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let mut held = LOCKED.lock().unwrap_or_else(PoisonError::into_inner);
        let held = held.get_or_insert_default();
        for path in &self.0 {
            held.remove(path);
        }
        RELEASED.notify_all();
    }
}
