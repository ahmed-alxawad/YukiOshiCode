//! Whether the user trusts a project, and what a change to the project must do to that trust.
//!
//! The fingerprint hashes everything in the project that an untrusted project may not use: the settings that
//! `untrusted` removes, the files of the config folders that run or authorize something, and the project files those
//! settings name. Other settings and prompt text may change freely. The store is one JSON file in the state folder.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::agent_definition::{self, Outcome};
use crate::error::ConfigError;
use crate::jsonc;
use crate::markdown;
use crate::normalize::{self, Normalized};
use crate::paths;
use crate::untrusted;

const STORE_FILE: &str = "project-trust.json";
const VERSION: u64 = 1;
const CONFIG_NAMES: &[&str] = &[
    "yukioshi.json",
    "yukioshi.jsonc",
    "opencode.json",
    "opencode.jsonc",
    "tui.json",
    "tui.jsonc",
];
const AGENT_KEYS: &[&str] =
    &["permissions", "permission", "request", "tools", "hooks", "mcpServers", "memory"];
const GENERATED: &[&str] = &[".gitignore", "package-lock.json", "bun.lock", "bun.lockb"];
const GIT_TIMEOUT_DEFAULT: Duration = Duration::from_millis(120_000);

/// Whether the project's trust is granted, changed, or missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Trusted,
    Changed,
    Untrusted,
}

/// One trusted project in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub trusted_at: String,
    pub fingerprint: String,
}

/// The store as it is on disk. A damaged store trusts nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Store {
    pub projects: Vec<Entry>,
}

/// Serializes grants and revocations in this process, since each one rewrites the whole store.
static STORE_LOCK: Mutex<()> = Mutex::new(());

/// The real path of a folder, so a symlink and its target share one trust decision.
pub fn canonical(directory: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(paths::lexical_resolve(
        &std::env::current_dir()?,
        &directory.to_string_lossy(),
    ))
}

/// Hashes the project's trust-relevant files. `root` must be the trust root (see `canonical`).
pub fn fingerprint(root: &Path) -> Result<String, ConfigError> {
    let mut hasher = Sha256::new();
    for file in project_files(root)? {
        let absolute = root.join(&file);
        let base = file.rsplit('/').next().unwrap_or(&file);
        let config = CONFIG_NAMES.contains(&base);
        if !config && (!in_config_folder(&file) || GENERATED.contains(&base)) {
            continue;
        }
        let Some(text) = read_optional(&absolute)? else { continue };
        if config {
            hash_config(root, &mut hasher, &file, &absolute, &text)?;
            continue;
        }
        if !file.ends_with(".md") {
            add(&mut hasher, &file, &text);
            continue;
        }
        hash_markdown(&mut hasher, &file, &text);
    }
    Ok(hex(&hasher.finalize()))
}

fn add(hasher: &mut Sha256, name: &str, content: &str) {
    hasher.update(name.as_bytes());
    hasher.update([0]);
    hasher.update(content.as_bytes());
    hasher.update([0]);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A config file hashes its removed settings, and the project files those settings name. A file that cannot be read
/// as settings is hashed whole.
fn hash_config(
    root: &Path,
    hasher: &mut Sha256,
    file: &str,
    absolute: &Path,
    text: &str,
) -> Result<(), ConfigError> {
    let Some(removed) = removed_settings(text) else {
        add(hasher, file, text);
        return Ok(());
    };
    if removed.is_empty() {
        return Ok(());
    }
    let encoded = serde_json::to_string(&Value::Object(removed.clone())).unwrap_or_default();
    add(hasher, file, &encoded);
    let settings = Value::Object(removed);
    let config_dir = absolute.parent().map(Path::to_path_buf).unwrap_or_default();
    for referenced in referenced_files(root, &config_dir, &settings)? {
        let relative = referenced
            .strip_prefix(root)
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let content = read_optional(&referenced)?.unwrap_or_default();
        add(hasher, &format!("{file} -> {relative}"), &content);
    }
    Ok(())
}

/// The settings that need trust, or None when the file cannot be read as settings. Keys without a rule are dropped
/// first, as the loader drops unknown names before it restricts.
fn removed_settings(text: &str) -> Option<Map<String, Value>> {
    let input = jsonc::parse(text).ok()?;
    let Normalized::Normalized { encoded, .. } = normalize::normalize(&input) else {
        return None;
    };
    let known: Map<String, Value> =
        encoded.into_iter().filter(|(name, _)| untrusted::rule_for(name).is_some()).collect();
    Some(untrusted::restrict(&known).removed)
}

/// A markdown agent hashes the fields that authorize or run something, and every field the untrusted rules withhold.
/// A command hashes its body only when the body runs a shell command.
fn hash_markdown(hasher: &mut Sha256, file: &str, text: &str) {
    let Some(parsed) = markdown::parse_option(text) else { return };
    if is_agent_file(file) {
        let selected: Vec<Value> = AGENT_KEYS
            .iter()
            .filter_map(|key| parsed.data.get(*key).map(|value| serde_json::json!([key, value])))
            .collect();
        let withheld = withheld_agent_fields(&parsed.data);
        if !selected.is_empty() || !withheld.is_empty() {
            let value = serde_json::json!([selected, withheld]);
            add(hasher, file, &value.to_string());
        }
    }
    if is_command_file(file) && untrusted::runs_shell(&parsed.content) {
        add(hasher, file, &parsed.content);
    }
}

/// The front matter entries that the untrusted agent rule does not keep, as `[name, value]` pairs. The definition is
/// read the way the loader reads it, so a Claude-style field counts as the permission it becomes.
fn withheld_agent_fields(data: &Map<String, Value>) -> Vec<Value> {
    let Outcome::Agent(agent) = agent_definition::from_fields("agent", data, "", false) else {
        return Vec::new();
    };
    let kept = untrusted::agent(&Value::Object(agent.clone())).unwrap_or(Value::Object(Map::new()));
    agent
        .iter()
        .filter(|(key, value)| kept.get(*key) != Some(*value))
        .map(|(key, value)| serde_json::json!([key, value]))
        .collect()
}

/// Whether a path has a config folder part: `.opencode` or `.yukioshi` followed by at least one more part.
fn in_config_folder(file: &str) -> bool {
    let parts: Vec<&str> = file.split('/').collect();
    (0..parts.len().saturating_sub(1)).any(|index| is_config_part(parts[index]))
}

fn is_config_part(part: &str) -> bool {
    part == ".opencode" || part == ".yukioshi"
}

/// `.opencode/agent/x.md` and its aliases: the kind folder must be followed by a file name.
fn is_agent_file(file: &str) -> bool {
    has_kind_folder(file, &["agent", "agents", "mode", "modes"])
}

fn is_command_file(file: &str) -> bool {
    has_kind_folder(file, &["command", "commands"])
}

fn has_kind_folder(file: &str, kinds: &[&str]) -> bool {
    let parts: Vec<&str> = file.split('/').collect();
    (0..parts.len()).any(|index| {
        is_config_part(parts[index]) && index + 2 < parts.len() && kinds.contains(&parts[index + 1])
    })
}

/// The project's files, sorted: the files git lists, or the root config names when the folder is not a repository,
/// plus every file in the root's config folders.
fn project_files(root: &Path) -> Result<Vec<String>, ConfigError> {
    let listed = git_listing(root)?;
    let mut all: BTreeSet<String> = listed.into_iter().collect();
    for folder in [".opencode", ".yukioshi"] {
        all.extend(walk(root, folder)?);
    }
    Ok(all.into_iter().filter(|file| !file.contains("node_modules/")).collect())
}

/// Git's view of the project's files. Only a time limit is an error; any other failure falls back to the root config
/// names, as a folder that is no repository has always done.
fn git_listing(root: &Path) -> Result<Vec<String>, ConfigError> {
    match run_git(root, &["ls-files", "-co", "--exclude-standard", "-z"])? {
        Some(stdout) => {
            Ok(stdout.split('\0').filter(|item| !item.is_empty()).map(str::to_string).collect())
        }
        None => Ok(CONFIG_NAMES.iter().map(|name| (*name).to_string()).collect()),
    }
}

/// Runs git with hooks and the file-system monitor off. `Ok(None)` when git fails; an error when it runs out of time.
fn run_git(root: &Path, args: &[&str]) -> Result<Option<String>, ConfigError> {
    let devnull = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut command = Command::new("git");
    command
        .args(["-c", "core.fsmonitor=false", "-c"])
        .arg(format!("core.hooksPath={devnull}"))
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else { return Ok(None) };
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buffer = String::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_string(&mut buffer);
        }
        buffer
    });
    let deadline = Instant::now() + git_timeout();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = reader.join().unwrap_or_default();
                return Ok(status.success().then_some(output));
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ConfigError::ProjectFilesUnchecked);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return Ok(None),
        }
    }
}

/// YUKIOSHI_GIT_TIMEOUT_MS when it is a positive number, else two minutes.
fn git_timeout() -> Duration {
    std::env::var("YUKIOSHI_GIT_TIMEOUT_MS")
        .ok()
        .and_then(|raw| raw.parse::<f64>().ok())
        .filter(|millis| millis.is_finite() && *millis > 0.0)
        .map_or(GIT_TIMEOUT_DEFAULT, |millis| Duration::from_millis(millis as u64))
}

/// Every file below a folder of the project, as posix relative paths. Folders that cannot be listed are empty.
fn walk(root: &Path, folder: &str) -> Result<Vec<String>, ConfigError> {
    let entries = match std::fs::read_dir(root.join(folder)) {
        Ok(entries) => entries,
        Err(error) if is_missing_folder(&error) => return Ok(Vec::new()),
        Err(error) => return Err(ConfigError::io(root.join(folder), error)),
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "node_modules" {
            continue;
        }
        let child = format!("{folder}/{name}");
        let is_folder = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        if is_folder {
            found.extend(walk(root, &child)?);
        } else {
            found.push(child);
        }
    }
    Ok(found)
}

fn is_missing_folder(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied
    )
}

/// Files that the settings name directly: a local plugin, or an MCP server script. A named folder counts with every
/// file in it. Files that those files import are not followed.
fn referenced_files(
    root: &Path,
    config_dir: &Path,
    settings: &Value,
) -> Result<Vec<PathBuf>, ConfigError> {
    let mut found: BTreeSet<String> = BTreeSet::new();
    let mut strings = Vec::new();
    collect_strings(settings, &mut strings);
    for token in strings.iter().flat_map(|text| text.split_whitespace()) {
        let value = token.trim_matches(|c| c == '"' || c == '\'');
        if value.is_empty() || value.starts_with('-') {
            continue;
        }
        let Some(candidate) = candidate_path(value, config_dir) else { continue };
        let Ok(relative) = candidate.strip_prefix(root) else { continue };
        if relative.as_os_str().is_empty() {
            continue;
        }
        match std::fs::metadata(&candidate) {
            Ok(info) if info.is_file() => {
                found.insert(candidate.to_string_lossy().into_owned());
            }
            Ok(info) if info.is_dir() => {
                let folder = relative.to_string_lossy().replace('\\', "/");
                for file in walk(root, &folder)? {
                    found.insert(root.join(&file).to_string_lossy().into_owned());
                }
            }
            _ => {}
        }
    }
    Ok(found.into_iter().map(PathBuf::from).collect())
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(entries) => entries.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

/// A token as a path: a `file://` URL is decoded, anything else is taken relative to the settings file's folder.
fn candidate_path(value: &str, config_dir: &Path) -> Option<PathBuf> {
    if let Some(rest) = value.strip_prefix("file://") {
        let decoded = percent_decode(rest)?;
        return Some(paths::lexical_resolve(Path::new("/"), &decoded));
    }
    Some(paths::lexical_resolve(config_dir, value))
}

/// Decodes `%XX` escapes. Returns None for a malformed escape, so the reference is not followed.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file text, or None when it is absent. Any other read error is reported, never treated as "no file".
fn read_optional(file: &Path) -> Result<Option<String>, ConfigError> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ConfigError::io(file, error)),
    }
}

/// The trust of one project as it is now. A store that cannot be read trusts nothing.
pub fn status(root: &Path, state_dir: &Path) -> Result<Status, ConfigError> {
    let store = read_store(state_dir)?;
    let root_text = root.to_string_lossy();
    let Some(entry) = store.projects.iter().find(|item| item.path == root_text) else {
        return Ok(Status::Untrusted);
    };
    if entry.fingerprint == fingerprint(root)? { Ok(Status::Trusted) } else { Ok(Status::Changed) }
}

/// Records the project as trusted as it is now.
pub fn grant(root: &Path, state_dir: &Path) -> Result<(), ConfigError> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut store = read_store(state_dir)?;
    let root_text = root.to_string_lossy().into_owned();
    store.projects.retain(|item| item.path != root_text);
    store.projects.push(Entry {
        path: root_text,
        trusted_at: iso_now(),
        fingerprint: fingerprint(root)?,
    });
    write_store(state_dir, &store)
}

/// Removes the trust of one project; other projects keep theirs.
pub fn revoke(root: &Path, state_dir: &Path) -> Result<(), ConfigError> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut store = read_store(state_dir)?;
    let root_text = root.to_string_lossy();
    store.projects.retain(|item| item.path != root_text);
    write_store(state_dir, &store)
}

/// Reads the store. A missing or damaged store is empty.
pub fn read_store(state_dir: &Path) -> Result<Store, ConfigError> {
    let Some(text) = read_optional(&state_dir.join(STORE_FILE))? else {
        return Ok(Store::default());
    };
    Ok(parse_store(&text).unwrap_or_default())
}

/// Parses the store, keeping only well-formed entries. A wrong version or shape is None.
pub fn parse_store(text: &str) -> Option<Store> {
    let data: Value = serde_json::from_str(text).ok()?;
    let object = data.as_object()?;
    if object.get("version")?.as_u64() != Some(VERSION) {
        return None;
    }
    let projects = object.get("projects")?.as_array()?;
    let entries = projects
        .iter()
        .filter_map(|item| {
            Some(Entry {
                path: item.get("path")?.as_str()?.to_string(),
                trusted_at: item.get("trustedAt")?.as_str()?.to_string(),
                fingerprint: item.get("fingerprint")?.as_str()?.to_string(),
            })
        })
        .collect();
    Some(Store { projects: entries })
}

fn store_json(store: &Store) -> Value {
    let projects: Vec<Value> = store
        .projects
        .iter()
        .map(|entry| {
            serde_json::json!({ "path": entry.path, "trustedAt": entry.trusted_at, "fingerprint": entry.fingerprint })
        })
        .collect();
    serde_json::json!({ "version": VERSION, "projects": projects })
}

/// Writes through a temporary file, so a crash cannot leave a half-written store. Only the user may read it.
fn write_store(state_dir: &Path, store: &Store) -> Result<(), ConfigError> {
    create_private_dir(state_dir)?;
    let target = state_dir.join(STORE_FILE);
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let temporary = state_dir.join(format!("{STORE_FILE}.{}.{nonce}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&store_json(store)).unwrap_or_default();
    let result = write_private_file(&temporary, text.as_bytes()).and_then(|()| {
        rename_with_retry(|| std::fs::rename(&temporary, &target), Duration::from_millis(100))
    });
    if let Err(source) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(ConfigError::io(&target, source));
    }
    Ok(())
}

fn create_private_dir(dir: &Path) -> Result<(), ConfigError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(|source| ConfigError::io(dir, source))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    std::io::Write::write_all(&mut file, bytes)
}

/// What the system answers while another program holds the file: EBUSY, or on Windows a sharing or
/// lock violation.
const BUSY: &[i32] = if cfg!(windows) { &[32, 33] } else { &[16] };

/// Retries a rename that Windows refuses for a moment, up to five tries. Other errors are returned at once.
pub fn rename_with_retry<F: FnMut() -> io::Result<()>>(
    mut rename: F,
    delay: Duration,
) -> io::Result<()> {
    const TRIES: u32 = 5;
    for attempt in 1..=TRIES {
        match rename() {
            Ok(()) => return Ok(()),
            Err(error) if attempt < TRIES && is_transient(&error) => std::thread::sleep(delay),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// EPERM, EACCES and EBUSY (and the Windows sharing violation) can clear after a moment.
fn is_transient(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::PermissionDenied)
        || error.raw_os_error().is_some_and(|code| BUSY.contains(&code))
}

/// The current time as an ISO 8601 UTC string with milliseconds, as JavaScript's `toISOString` writes it.
pub fn iso_now() -> String {
    let millis =
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    iso_from_millis(millis)
}

/// Formats milliseconds since the Unix epoch.
pub fn iso_from_millis(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000);
    let in_day = millis.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second, ms) =
        (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1000 % 60, in_day % 1000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// Days since 1970-01-01 to a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
