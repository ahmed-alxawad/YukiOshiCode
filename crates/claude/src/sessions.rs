//! The sessions that Claude Code keeps on disk: `<config>/projects/<folder name>/<session>.jsonl`.
//! The folder name is the working folder with every UTF-16 unit that is not an ASCII letter or
//! digit replaced by `-`. Two folders can share a name, so each file's `cwd` must match too. Only
//! the newest files are read, and only their start and end: a transcript can be many megabytes.
//! Links are never followed, and nothing read here is logged.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yukioshi_agent_jobtools::redact::redact;
use yukioshi_agent_protocol::{Millis, SessionSummary};

/// Newest files read for one listing.
const LISTED_FILES: usize = 50;
/// Bytes read at the start and at the end of a file. A shorter file is read whole.
const EDGE_BYTES: u64 = 64 * 1024;
/// Longest title, in characters.
const TITLE_CHARS: usize = 80;
/// A session changed this recently may still be running in the user's own Claude Code.
const IN_USE_WINDOW: Duration = Duration::from_secs(60);
/// Longest session id accepted. Claude Code uses UUIDs.
const MAX_ID_CHARS: usize = 128;

/// Claude Code's configuration folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub(crate) fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".claude"))
}

/// The name of a folder's directory under `projects`, as Claude Code writes it.
pub(crate) fn project_name(folder: &Path) -> String {
    let mut name = String::new();
    for c in folder.to_string_lossy().chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                name.push('-');
            }
        }
    }
    name
}

/// The sessions of `folder`, newest first. A missing folder gives an empty list.
pub(crate) fn list(
    config: &Path,
    folder: &Path,
    now: SystemTime,
) -> io::Result<Vec<SessionSummary>> {
    let dir = config.join("projects").join(project_name(folder));
    let meta = match fs::symlink_metadata(&dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    // A link is not followed, so a folder that is a link gives nothing.
    if !meta.is_dir() {
        return Ok(Vec::new());
    }
    let folder_real = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());

    let mut files = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let Ok(entry) = entry else { continue };
        let Some(id) = session_id(&entry.path()) else { continue };
        // The type of the entry itself, so that a link is skipped rather than followed.
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let modified = entry.metadata().and_then(|meta| meta.modified()).unwrap_or(UNIX_EPOCH);
        files.push((modified, entry.path(), id));
    }
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    files.truncate(LISTED_FILES);

    let mut found = Vec::new();
    for (modified, path, id) in files {
        let Ok(lines) = read_edges(&path) else { continue };
        let owner = lines.iter().find_map(|line| line.get("cwd").and_then(Value::as_str));
        // A file without a folder, or with another one, is not this folder's session.
        let Some(cwd) = owner else { continue };
        if !same_folder(cwd, folder, &folder_real) {
            continue;
        }
        let possibly_in_use = in_use(modified, now);
        found.push(SessionSummary {
            id,
            title: title(&lines),
            updated: Some(millis(modified)),
            possibly_in_use,
        });
    }
    Ok(found)
}

/// Whether a resume of this session must be a fork. A session changed within the last minute may
/// be running in the user's own Claude Code, and a link or an unreadable file is never written
/// into. A missing file is not a fork: the resume fails as it always did.
pub(crate) fn fork_needed(config: &Path, folder: &Path, id: &str, now: SystemTime) -> bool {
    let path = config.join("projects").join(project_name(folder)).join(format!("{id}.jsonl"));
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => match meta.modified() {
            Ok(modified) => in_use(modified, now),
            Err(_) => true,
        },
        Ok(_) => true,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

/// The session id of a transcript file name: `<id>.jsonl` with a plain id.
fn session_id(path: &Path) -> Option<String> {
    if path.extension()? != "jsonl" {
        return None;
    }
    let id = path.file_stem()?.to_str()?;
    let plain = !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    plain.then(|| id.to_string())
}

fn same_folder(cwd: &str, folder: &Path, folder_real: &Path) -> bool {
    let cwd = Path::new(cwd);
    cwd == folder || cwd == folder_real
}

fn in_use(modified: SystemTime, now: SystemTime) -> bool {
    match now.duration_since(modified) {
        Ok(age) => age < IN_USE_WINDOW,
        // A time in the future is treated as recent.
        Err(_) => true,
    }
}

fn millis(time: SystemTime) -> Millis {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |age| u64::try_from(age.as_millis()).unwrap_or(u64::MAX))
}

/// The JSON objects at the start and at the end of a file. Lines that do not parse, and the
/// partial line cut by each read, are skipped.
fn read_edges(path: &Path) -> io::Result<Vec<Value>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut lines = Vec::new();
    if len <= 2 * EDGE_BYTES {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        push_lines(&bytes, &mut lines);
        return Ok(lines);
    }
    let mut head = vec![0u8; EDGE_BYTES as usize];
    file.read_exact(&mut head)?;
    // The last line of the head is cut by the read.
    let cut = head.iter().rposition(|&byte| byte == b'\n').map_or(0, |at| at + 1);
    push_lines(&head[..cut], &mut lines);

    file.seek(SeekFrom::Start(len - EDGE_BYTES))?;
    let mut tail = vec![0u8; EDGE_BYTES as usize];
    file.read_exact(&mut tail)?;
    // The first line of the tail is cut by the read.
    let start = tail.iter().position(|&byte| byte == b'\n').map_or(tail.len(), |at| at + 1);
    push_lines(&tail[start..], &mut lines);
    Ok(lines)
}

fn push_lines(bytes: &[u8], lines: &mut Vec<Value>) {
    for line in bytes.split(|&byte| byte == b'\n') {
        if let Ok(value) = serde_json::from_slice::<Value>(line)
            && value.is_object()
        {
            lines.push(value);
        }
    }
}

/// The summary of the session, else its first user text. Control characters become spaces,
/// secrets are masked, and the text is cut to `TITLE_CHARS`.
fn title(lines: &[Value]) -> Option<String> {
    let summary = lines.iter().find_map(|line| {
        if line.get("type").and_then(Value::as_str) != Some("summary") {
            return None;
        }
        line.get("summary").and_then(Value::as_str).filter(|text| !text.trim().is_empty())
    });
    let text = match summary {
        Some(text) => text,
        None => lines.iter().find_map(first_user_text)?,
    };
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let masked = redact(&flat);
    let title: String = masked.chars().take(TITLE_CHARS).collect();
    (!title.is_empty()).then_some(title)
}

fn first_user_text(line: &Value) -> Option<&str> {
    if line.get("type").and_then(Value::as_str) != Some("user") {
        return None;
    }
    if line.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let content = line.get("message")?.get("content")?;
    if let Some(text) = content.as_str() {
        return (!text.trim().is_empty()).then_some(text);
    }
    content.as_array()?.iter().find_map(|part| {
        if part.get("type").and_then(Value::as_str) != Some("text") {
            return None;
        }
        part.get("text").and_then(Value::as_str).filter(|text| !text.trim().is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_non_alphanumeric_unit_becomes_a_dash() {
        assert_eq!(project_name(Path::new("/home/a/my.app_x")), "-home-a-my-app-x");
        // One non-BMP character is two UTF-16 units.
        assert_eq!(project_name(Path::new("/x/\u{1F600}")), "-x---");
    }

    #[test]
    fn a_plain_session_id_is_accepted_and_others_are_not() {
        assert_eq!(session_id(Path::new("a/3f2a-9_b.jsonl")).as_deref(), Some("3f2a-9_b"));
        assert_eq!(session_id(Path::new("a/--flag.jsonl")).as_deref(), Some("--flag"));
        assert_eq!(session_id(Path::new("a/bad id.jsonl")), None);
        assert_eq!(session_id(Path::new("a/x.txt")), None);
        assert_eq!(session_id(Path::new("a/.jsonl")), None);
    }

    #[test]
    fn a_title_is_cut_and_has_no_control_characters() {
        let line = serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": format!("a\u{7}b\n{}", "c".repeat(200))}
        });
        let title = title(&[line]).expect("a title");
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.starts_with("a b c"));
        assert!(!title.chars().any(char::is_control));
    }
}
