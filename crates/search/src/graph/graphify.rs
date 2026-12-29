//! Graphify's graph: a node-link JSON file written by the Graphify tool, read and mapped into the same store as the
//! local graph. The file must sit inside the workspace; a file above the limit size is not read.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::Value;

use super::provider::{CodeGraphProvider, ProviderName, Status};
use super::store::GraphStore;
use super::{ImportantFile, Neighbor, Relation, Symbol, SymbolKind};
use crate::child_env::child_environment;
use crate::paths::js_trim;

pub const DEFAULT_GRAPH_PATH: &str = "graphify-out/graph.json";
const DEFAULT_MAX_GRAPH_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct GraphifyConfig {
    pub workspace_root: PathBuf,
    pub graph_path: Option<String>,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub timeout: Option<Duration>,
    pub max_graph_bytes: Option<u64>,
}

/// The first value that is present and not null, as JavaScript's `??` picks it.
fn first_set<'a>(node: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().filter_map(|key| node.get(*key)).find(|value| !value.is_null())
}

/// The id as JavaScript's `String()` writes it, for strings and numbers; anything else has no id.
fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => {
            Some(number.as_f64().map_or_else(|| number.to_string(), js_number_text))
        }
        _ => None,
    }
}

fn js_number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.as_f64().map_or_else(String::new, js_number_text),
        _ => String::new(),
    }
}

/// Makes a path relative to the workspace root. Returns `None` for paths that leave the workspace.
pub fn normalize_path(value: &Value, root: &str) -> Option<String> {
    let text = value.as_str()?;
    if js_trim(text).is_empty() {
        return None;
    }
    let mut path = text.replace('\\', "/");
    let root = root.replace('\\', "/");
    let normalized_root = root.trim_end_matches('/');
    let prefix = format!("{}/", normalized_root.to_lowercase());
    if path.to_lowercase().starts_with(&prefix) {
        path = path[normalized_root.len() + 1..].to_string();
    }
    if let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    let drive = path.len() >= 3 && path.as_bytes()[0].is_ascii_alphabetic() && &path[1..3] == ":/";
    if path.starts_with('/') || drive || path.split('/').any(|part| part == "..") {
        return None;
    }
    Some(path)
}

/// Turns Graphify's kind text into a symbol kind, by the words it contains, in the same order as the TypeScript.
fn graph_kind(value: Option<&Value>) -> SymbolKind {
    let text = value.and_then(Value::as_str).unwrap_or("").to_lowercase();
    let has = |word: &str| text.contains(word);
    if has("class") {
        SymbolKind::Class
    } else if has("interface") {
        SymbolKind::Interface
    } else if has("method") {
        SymbolKind::Method
    } else if has("func") || has("def") {
        SymbolKind::Function
    } else if has("enum") {
        SymbolKind::Enum
    } else if has("type") {
        SymbolKind::Type
    } else if has("var") || has("const") {
        SymbolKind::Variable
    } else if has("module") || has("file") {
        SymbolKind::Module
    } else {
        SymbolKind::Other
    }
}

/// The relation names Graphify uses, mapped to the store's relations. Anything else is a plain "related" link.
fn relation_of(text: &str) -> Relation {
    match text.to_lowercase().as_str() {
        "imports" | "import" | "imports_from" | "depends_on" | "uses" => Relation::Imports,
        "calls" | "call" | "invokes" => Relation::Calls,
        "tests" => Relation::Tests,
        "tested_by" => Relation::TestedBy,
        "contains" | "defines" | "method" => Relation::Contains,
        _ => Relation::Related,
    }
}

struct NodeInfo {
    path: Option<String>,
    name: String,
    kind: SymbolKind,
    line: Option<usize>,
    is_file: bool,
}

/// Maps a parsed node-link document onto a store. Nodes without a usable path still count as ids for edges.
pub fn map_graphify_graph(document: &Value, workspace_root: &str) -> GraphStore {
    let empty = Value::Null;
    let root = if document.is_object() { document } else { &empty };
    let graph = root.get("graph").filter(|g| g.is_object()).unwrap_or(&empty);
    let array_of =
        |value: Option<&Value>| value.and_then(Value::as_array).cloned().unwrap_or_default();
    let nodes = if graph.get("nodes").is_some_and(Value::is_array) {
        array_of(graph.get("nodes"))
    } else {
        array_of(root.get("nodes"))
    };
    let edges = if graph.get("links").is_some_and(Value::is_array) {
        array_of(graph.get("links"))
    } else if graph.get("edges").is_some_and(Value::is_array) {
        array_of(graph.get("edges"))
    } else if root.get("links").is_some_and(Value::is_array) {
        array_of(root.get("links"))
    } else {
        array_of(root.get("edges"))
    };
    let mut store = GraphStore::new();
    let mut by_id: std::collections::HashMap<String, NodeInfo> = std::collections::HashMap::new();
    for node in &nodes {
        let Some(id) = node.get("id").and_then(id_text) else {
            continue;
        };
        let info = node_info(node, workspace_root);
        if let Some(path) = &info.path {
            store.add_file(path);
            if !info.is_file {
                store.add_symbol(Symbol {
                    name: info.name.clone(),
                    kind: info.kind,
                    path: path.clone(),
                    line: info.line,
                    exported: None,
                });
            }
        }
        by_id.insert(id, info);
    }
    for edge in &edges {
        let source = by_id.get(&text_of(first_set(edge, &["source", "from"])));
        let target = by_id.get(&text_of(first_set(edge, &["target", "to"])));
        let (Some(source), Some(target)) = (source, target) else { continue };
        let (Some(from), Some(to)) = (&source.path, &target.path) else { continue };
        if from == to {
            continue;
        }
        let label = text_of(first_set(edge, &["relation", "type", "label"]));
        store.add_edge(from, to, relation_of(&label));
    }
    store
}

fn node_info(node: &Value, workspace_root: &str) -> NodeInfo {
    let path = first_set(node, &["source_file", "file", "path", "filepath"])
        .and_then(|value| normalize_path(value, workspace_root));
    let location_line =
        node.get("source_location").and_then(Value::as_str).and_then(first_number_after_l);
    // A numeric line is used even when it is 0; the location is only read when there is no numeric line.
    let line = match node.get("line") {
        Some(Value::Number(number)) => number.as_u64().map(|n| n as usize),
        _ => location_line,
    }
    .filter(|n| *n != 0);
    let name =
        match (node.get("label").and_then(Value::as_str), node.get("name").and_then(Value::as_str))
        {
            (Some(label), _) => label.to_string(),
            (None, Some(name)) => name.to_string(),
            (None, None) => text_of(node.get("id")),
        };
    let kind = graph_kind(first_set(node, &["kind", "type", "node_type"]));
    let basename = path.as_deref().and_then(|p| p.rsplit('/').next());
    let is_file = kind == SymbolKind::Module
        || (path.is_some()
            && line.is_none()
            && (Some(name.as_str()) == path.as_deref()
                || basename.is_some_and(|b| name.ends_with(b))));
    NodeInfo { path, name, kind, line, is_file }
}

/// The number after the first "L" in a location such as "L12", as the TypeScript regular expression finds it.
fn first_number_after_l(text: &str) -> Option<usize> {
    let start = text.find('L')? + 1;
    let digits: String = text[start..].chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() { None } else { digits.parse().ok() }
}

/// What is known about the graph file before it is read: whether it exists, when it changed, and any problem.
#[derive(Debug, Clone, PartialEq)]
struct Health {
    absolute: PathBuf,
    exists: bool,
    modified_ms: Option<f64>,
    problem: Option<String>,
}

fn graph_health(config: &GraphifyConfig) -> Health {
    let graph_path = config.graph_path.as_deref().unwrap_or(DEFAULT_GRAPH_PATH);
    let absolute = lexical_normalize(&config.workspace_root.join(graph_path));
    let missing = |absolute: PathBuf, problem: Option<String>| Health {
        absolute,
        exists: false,
        modified_ms: None,
        problem,
    };
    if !inside(&config.workspace_root, &absolute) {
        return missing(absolute, Some("graphPath must be inside the workspace.".to_string()));
    }
    // A file that cannot be read counts as missing, as the TypeScript access check does.
    if fs::File::open(&absolute).is_err() {
        return missing(absolute, None);
    }
    let Ok(info) = fs::metadata(&absolute) else {
        return missing(absolute, None);
    };
    if !info.is_file() {
        return missing(absolute, None);
    }
    let modified_ms = info
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0);
    let max = config.max_graph_bytes.unwrap_or(DEFAULT_MAX_GRAPH_BYTES);
    if info.len() > max {
        let mib = (max as f64 / 1024.0 / 1024.0).round();
        let problem = Some(format!("The graph file is larger than {mib} MiB."));
        return Health { absolute, exists: true, modified_ms, problem };
    }
    Health { absolute, exists: true, modified_ms, problem: None }
}

/// Removes `.` and `..` without touching the disk, as `path.resolve` does.
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// True when the (normalised) path is the root or below it.
fn inside(root: &Path, path: &Path) -> bool {
    let root = lexical_normalize(root);
    path.strip_prefix(&root)
        .is_ok_and(|rest| !rest.components().any(|c| matches!(c, Component::ParentDir)))
}

/// Output kept from the end of the error stream. Only the last lines are shown, so older output is dropped.
const STDERR_KEEP: usize = 64 * 1024;
/// How often the child is checked for an exit while it runs.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Runs the configured Graphify command in the workspace and waits for it, with a timeout.
/// Returns whether it succeeded and a message for the status line.
///
/// The error stream is read while the program runs, so a program that writes a lot cannot fill the pipe and wait
/// forever. The child gets the same filtered environment as the other child programs.
pub fn run_graphify(config: &GraphifyConfig) -> (bool, String) {
    let Some(command) = config.command.as_deref() else {
        return (false, "No Graphify command is configured.".to_string());
    };
    let timeout = config.timeout.unwrap_or(DEFAULT_TIMEOUT);
    let args: Vec<String> = config.args.clone().unwrap_or_else(|| vec![".".to_string()]);
    let spawned = Command::new(command)
        .args(&args)
        .current_dir(&config.workspace_root)
        .env_clear()
        .envs(child_environment())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return (false, format!("Graphify could not start: {error}")),
    };
    let reader = child.stderr.take().map(|stream| std::thread::spawn(move || read_tail(stream)));
    wait_for_child(&mut child, reader, timeout)
}

fn wait_for_child(
    child: &mut std::process::Child,
    reader: Option<std::thread::JoinHandle<String>>,
    timeout: Duration,
) -> (bool, String) {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr = reader.and_then(|handle| handle.join().ok()).unwrap_or_default();
                return match status.code() {
                    Some(0) => (true, REBUILT.to_string()),
                    code => (false, exit_message(code, &stderr)),
                };
            }
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(POLL_INTERVAL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                // The reader is left to finish on its own: a program the child started may still hold the stream.
                return (false, timeout_message(timeout));
            }
            Err(error) => return (false, format!("Graphify could not be waited for: {error}")),
        }
    }
}

const REBUILT: &str = "Graphify rebuilt the graph.";

/// The status line for a program that exited without success: its code and the last three lines it wrote.
pub fn exit_message(code: Option<i32>, stderr: &str) -> String {
    let lines: Vec<&str> =
        stderr.trim().split('\n').map(|line| line.trim_end_matches('\r')).collect();
    let last = lines[lines.len().saturating_sub(3)..].join(" ");
    let code = code.map_or_else(|| "null".to_string(), |c| c.to_string());
    format!("Graphify exited with code {code}: {last}")
}

/// The status line for a program that ran past its time limit. The limit is shown in whole seconds, rounded.
pub fn timeout_message(timeout: Duration) -> String {
    format!("Graphify timed out after {}s.", timeout.as_secs_f64().round() as u64)
}

/// Reads a stream to its end and keeps only the last part of it. Invalid UTF-8 is replaced, as in the TypeScript code.
fn read_tail(mut stream: impl std::io::Read) -> String {
    let mut tail: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                tail.extend_from_slice(&chunk[..count]);
                if tail.len() > 2 * STDERR_KEEP {
                    tail.drain(..tail.len() - STDERR_KEEP);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    if tail.len() > STDERR_KEEP {
        tail.drain(..tail.len() - STDERR_KEEP);
    }
    String::from_utf8_lossy(&tail).into_owned()
}

/// The graph from the Graphify file, loaded when it has changed since the last load.
pub struct GraphifyProvider {
    config: GraphifyConfig,
    store: Option<GraphStore>,
    loaded_mtime: Option<f64>,
    newest_change_ms: f64,
    last_problem: Option<String>,
}

impl GraphifyProvider {
    pub fn new(config: GraphifyConfig) -> Self {
        Self { config, store: None, loaded_mtime: None, newest_change_ms: 0.0, last_problem: None }
    }

    /// Records a change in the workspace; the graph is not fresh until it is loaded after this time.
    pub fn note_workspace_change(&mut self, mtime_ms: f64) {
        self.newest_change_ms = self.newest_change_ms.max(mtime_ms);
    }

    fn ensure_loaded(&mut self, force: bool) {
        if self.store.is_some() && !force {
            return;
        }
        let health = graph_health(&self.config);
        if !health.exists || health.problem.is_some() {
            self.store = None;
            self.loaded_mtime = None;
            if health.problem.is_some() {
                self.last_problem = health.problem;
            }
            return;
        }
        if !force && self.loaded_mtime == health.modified_ms {
            return;
        }
        match read_graph(&health.absolute, &self.config.workspace_root) {
            Ok(store) => {
                self.loaded_mtime = health.modified_ms;
                self.last_problem = (store.node_count() == 0)
                    .then(|| "The Graphify graph contained no usable nodes.".to_string());
                self.store = (store.node_count() > 0).then_some(store);
            }
            Err(message) => {
                self.store = None;
                self.loaded_mtime = None;
                self.last_problem =
                    Some(format!("The Graphify graph could not be read: {message}"));
            }
        }
    }
}

fn read_graph(path: &Path, workspace_root: &Path) -> Result<GraphStore, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let document: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    Ok(map_graphify_graph(&document, &workspace_root.to_string_lossy()))
}

impl CodeGraphProvider for GraphifyProvider {
    fn name(&self) -> ProviderName {
        ProviderName::Graphify
    }

    fn status(&mut self) -> Status {
        self.ensure_loaded(false);
        let available = self.store.is_some();
        let fresh = available && self.loaded_mtime.is_some_and(|m| m >= self.newest_change_ms);
        let (node_count, edge_count) =
            self.store.as_ref().map_or((0, 0), |s| (s.node_count(), s.edge_count()));
        let message = if available {
            let stale = if fresh { "" } else { " (older than recent changes)" };
            format!("Graphify graph: {node_count} files, {edge_count} links{stale}.")
        } else {
            self.last_problem.clone().unwrap_or_else(|| {
                format!(
                    "No Graphify graph found at {}.",
                    self.config.graph_path.as_deref().unwrap_or(DEFAULT_GRAPH_PATH)
                )
            })
        };
        Status {
            provider: ProviderName::Graphify,
            available,
            fresh,
            built_at: self.loaded_mtime.filter(|m| *m != 0.0).map(iso_utc),
            node_count,
            edge_count,
            message,
            degraded: false,
            not_installed: (!available && self.last_problem.is_none()).then_some(true),
        }
    }

    fn refresh(&mut self) -> Status {
        if self.config.command.is_some() {
            let (ok, message) = run_graphify(&self.config);
            if !ok {
                self.last_problem = Some(message);
            }
        }
        self.store = None;
        self.loaded_mtime = None;
        self.ensure_loaded(true);
        self.status()
    }

    fn find_symbols(&mut self, text: &str, limit: usize) -> Vec<Symbol> {
        self.store.as_ref().map_or_else(Vec::new, |s| s.find_symbols(text, limit))
    }

    fn neighbors(&mut self, path: &str, depth: usize, limit: usize) -> Vec<Neighbor> {
        self.store.as_ref().map_or_else(Vec::new, |s| s.neighbors(path, depth, limit))
    }

    fn path(&mut self, from: &str, to: &str) -> Option<Vec<String>> {
        self.store.as_ref().and_then(|s| s.shortest_path(from, to, 8))
    }

    fn important_files(&mut self, limit: usize) -> Vec<ImportantFile> {
        self.store.as_ref().map_or_else(Vec::new, |s| s.important_files(limit))
    }
}

/// Formats milliseconds since the Unix epoch as the ISO 8601 text JavaScript's `toISOString` gives.
pub fn iso_utc(ms: f64) -> String {
    let total = ms.floor() as i64;
    let millis = total.rem_euclid(1000);
    let days = total.div_euclid(86_400_000);
    let day_ms = total.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (day_ms / 3_600_000, day_ms / 60_000 % 60, day_ms / 1000 % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Year, month and day for a count of days since 1970-01-01 (proleptic Gregorian calendar).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
