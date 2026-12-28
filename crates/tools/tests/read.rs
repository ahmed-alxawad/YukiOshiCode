//! Tests of the read tool. The golden cases were produced by the TypeScript tool (tests/golden/read/make.ts);
//! every model text, error message, attachment and permission question must match them letter for letter.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use yukioshi_tools::host::{Ask, Context, Denied, Host, Permissions};
use yukioshi_tools::read::{self, DESCRIPTION};
use yukioshi_tools::workspace::Workspace;

const GOLDEN: &str = include_str!("golden/read/read-cases.json");

struct NoHost;

impl Host for NoHost {
    fn protected_reason(&self, _judged: &Path) -> Option<String> {
        None
    }

    fn write_refusal(&self, _absolute: &Path) -> Option<String> {
        None
    }
}

/// Allows everything except the one resource a case denies, and keeps the questions in order.
struct Recorder {
    asks: RefCell<Vec<(String, Vec<String>)>>,
    denied: Option<String>,
}

impl Permissions for Recorder {
    fn assert(&self, ask: &Ask) -> Result<(), Denied> {
        self.asks.borrow_mut().push((ask.action.to_owned(), ask.resources.clone()));
        if self.denied.as_ref().is_some_and(|deny| ask.resources.contains(deny)) {
            return Err(Denied { message: format!("Permission denied: {}", ask.action) });
        }
        Ok(())
    }

    fn allows(&self, ask: &Ask) -> bool {
        self.denied.as_ref().is_none_or(|deny| !ask.resources.contains(deny))
    }
}

fn decode_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap_or(0))
        .collect()
}

/// The bytes a file recipe describes: text, hex, repeated text, or numbered lines.
fn build_bytes(spec: &Value) -> Vec<u8> {
    if let Some(text) = spec["text"].as_str() {
        return text.as_bytes().to_vec();
    }
    if let Some(hex) = spec["hex"].as_str() {
        return decode_hex(hex);
    }
    if let Some(repeat) = spec["repeat"].as_str() {
        return repeat.repeat(spec["count"].as_u64().unwrap_or(0) as usize).into_bytes();
    }
    let numbered = &spec["numbered"];
    let count = numbered["count"].as_u64().unwrap_or(0);
    let width = numbered["width"].as_u64().unwrap_or(0) as usize;
    let fill = numbered["fill"].as_str().unwrap_or("x");
    let sep = numbered["sep"].as_str().unwrap_or("\n");
    let lines: Vec<String> =
        (1..=count).map(|index| pad_end(&index.to_string(), width, fill)).collect();
    let mut text = lines.join(sep);
    if numbered["tail"].as_bool().unwrap_or(false) {
        text.push_str(sep);
    }
    text.into_bytes()
}

/// `String.prototype.padEnd` for a one-character fill.
fn pad_end(text: &str, width: usize, fill: &str) -> String {
    let missing = width.saturating_sub(text.chars().count());
    format!("{text}{}", fill.repeat(missing))
}

/// The bytes of one file item, with the optional padding and patches applied in that order.
fn item_bytes(item: &Value) -> Vec<u8> {
    let mut bytes = build_bytes(item);
    if let Some(pad) = item["pad"].as_u64() {
        bytes.resize(bytes.len().max(pad as usize), 0);
    }
    for patch in item["patch"].as_array().into_iter().flatten() {
        let at = patch["at"].as_u64().unwrap_or(0) as usize;
        let patch_bytes = decode_hex(patch["hex"].as_str().unwrap_or(""));
        bytes[at..at + patch_bytes.len()].copy_from_slice(&patch_bytes);
    }
    bytes
}

fn expand(text: &str, tmp: &Path, out: &Path) -> String {
    text.replace("<TMP>", &tmp.to_string_lossy()).replace("<OUT>", &out.to_string_lossy())
}

/// Creates the files, folders, pipes and links of a case under `root`.
fn write_items(root: &Path, items: &Value, tmp: &Path, out: &Path) {
    for item in items.as_array().into_iter().flatten() {
        let target = root.join(item["path"].as_str().unwrap_or(""));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create folder");
        }
        if item["dir"].as_bool() == Some(true) {
            fs::create_dir_all(&target).expect("create folder");
        } else if item["fifo"].as_bool() == Some(true) {
            make_fifo(&target);
        } else if let Some(link) = item["link"].as_str() {
            make_link(&expand(link, tmp, out), &target);
        } else {
            fs::write(&target, item_bytes(item)).expect("write file");
        }
    }
}

#[cfg(unix)]
fn make_fifo(target: &Path) {
    let status = std::process::Command::new("mkfifo").arg(target).status().expect("run mkfifo");
    assert!(status.success(), "mkfifo failed");
}

#[cfg(not(unix))]
fn make_fifo(_target: &Path) {}

#[cfg(unix)]
fn make_link(target: &str, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create link");
}

#[cfg(not(unix))]
fn make_link(_target: &str, _link: &Path) {}

/// Replaces the real temporary folders with the placeholders, as the golden file has them.
fn collapse(value: Value, tmp: &Path, out: &Path) -> Value {
    match value {
        Value::String(text) => {
            let text = text.replace(&tmp.to_string_lossy().into_owned(), "<TMP>");
            Value::String(text.replace(&out.to_string_lossy().into_owned(), "<OUT>"))
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|item| collapse(item, tmp, out)).collect())
        }
        Value::Object(map) => Value::Object(
            map.into_iter().map(|(key, item)| (key, collapse(item, tmp, out))).collect(),
        ),
        other => other,
    }
}

/// Runs one golden case and returns what the Rust tool produced in the golden file's own shape.
fn run_case(case: &Value) -> Value {
    let tmp = tempfile::tempdir().expect("temporary folder");
    let out = tempfile::tempdir().expect("temporary folder");
    let (tmp_root, out_root) = (tmp.path().to_path_buf(), out.path().to_path_buf());
    write_items(&tmp_root, &case["files"], &tmp_root, &out_root);
    write_items(&out_root, &case["outside"], &tmp_root, &out_root);
    let cwd = tmp_root.join(case["cwd"].as_str().unwrap_or("."));
    let home = tmp_root.join("home");
    let workspace = Workspace {
        cwd: cwd.clone(),
        location: cwd.clone(),
        worktree: cwd.ancestors().last().map(Path::to_path_buf).unwrap_or_default(),
        home,
    };
    let recorder = Recorder {
        asks: RefCell::new(Vec::new()),
        denied: case["deny"].as_str().map(str::to_owned),
    };
    let host = NoHost;
    let context = Context { workspace: &workspace, permissions: &recorder, host: &host };
    let input = &case["input"];
    let path = expand(input["path"].as_str().unwrap_or(""), &tmp_root, &out_root);
    let offset = input["offset"].as_i64();
    let limit = input["limit"].as_u64();
    let result = match read::read(&context, &path, offset, limit) {
        Ok(output) => {
            let mut content = vec![json!({"type": "text", "text": output.text})];
            for file in &output.files {
                content.push(
                    json!({"type": "file", "uri": file.uri, "mime": file.mime, "name": file.name}),
                );
            }
            json!({"status": "completed", "content": content, "metadata": output.metadata, "error": null})
        }
        Err(error) => {
            json!({"status": "error", "content": null, "metadata": null, "error": {"message": error.message}})
        }
    };
    let asks: Vec<Value> = recorder
        .asks
        .borrow()
        .iter()
        .map(|(action, resources)| json!({"action": action, "resources": resources}))
        .collect();
    let mut actual = result;
    actual["asks"] = Value::Array(asks);
    collapse(actual, &tmp_root, &out_root)
}

/// The golden case in the shape `run_case` returns. The TypeScript error type has no counterpart here, so
/// only the message of an error is compared.
fn expected_of(case: &Value) -> Value {
    let error = match case["error"]["message"].as_str() {
        Some(message) => json!({"message": message}),
        None => Value::Null,
    };
    json!({
        "status": case["status"],
        "content": case["content"],
        "metadata": case["metadata"],
        "error": error,
        "asks": case["asks"],
    })
}

#[test]
fn description_and_schema_match_the_typescript_tool() {
    let golden: Value = serde_json::from_str(GOLDEN).expect("golden JSON");
    assert_eq!(DESCRIPTION, golden["definition"]["description"].as_str().expect("description"));
    assert_eq!(read::parameters(), golden["definition"]["parameters"]);
}

const KNOWN_COLLATION_FAULTS: &[&str] = &[];

#[test]
fn golden_cases_match_the_typescript_tool() {
    let golden: Value = serde_json::from_str(GOLDEN).expect("golden JSON");
    let cases = golden["cases"].as_array().expect("cases");
    assert!(cases.len() >= 160, "expected at least 160 cases, found {}", cases.len());
    let mut failures = Vec::new();
    for case in cases {
        let actual = run_case(case);
        let expected = expected_of(case);
        if actual != expected {
            let name = case["name"].as_str().unwrap_or("?").to_owned();
            failures.push((
                name.clone(),
                format!("{name}:\n  expected {expected}\n  actual   {actual}"),
            ));
        }
    }
    let names: Vec<&str> = failures.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        KNOWN_COLLATION_FAULTS,
        "unexpected differences:\n{}",
        failures.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n")
    );
}

fn workspace_at(root: &Path) -> Workspace {
    Workspace {
        cwd: root.to_path_buf(),
        location: root.to_path_buf(),
        worktree: root.ancestors().last().map(Path::to_path_buf).unwrap_or_default(),
        home: root.join("home"),
    }
}

/// The text of one read, or the error message, for a file under the workspace.
fn read_text(
    workspace: &Workspace,
    path: &str,
    offset: Option<i64>,
    limit: Option<u64>,
) -> Result<String, String> {
    let recorder = Recorder { asks: RefCell::new(Vec::new()), denied: None };
    let host = NoHost;
    let context = Context { workspace, permissions: &recorder, host: &host };
    read::read(&context, path, offset, limit)
        .map(|output| output.text)
        .map_err(|error| error.message)
}

/// Reading the same file again, with the line starts already recorded, gives what a first read gives.
/// Each offset is read first from a file that has no record, then from a copy with no record of its own.
#[test]
fn recorded_pages_match_first_reads() {
    let directory = tempfile::tempdir().expect("temporary folder");
    let workspace = workspace_at(directory.path());
    let mut text = String::new();
    for index in 1..=60_000 {
        text.push_str(&pad_end(&index.to_string(), 50, "x"));
        text.push('\n');
    }
    let mut bytes = text.into_bytes();
    bytes[3_000_000] = 0;
    fs::write(directory.path().join("big.txt"), &bytes).expect("write big file");
    let offsets: [Option<i64>; 9] = [
        Some(1),
        Some(2000),
        Some(45_000),
        Some(-5),
        Some(-10_000),
        Some(70_000),
        Some(30_000),
        None,
        Some(59_999),
    ];
    let mut copies = 0;
    for offset in offsets {
        let limit = Some(3);
        let warm = read_text(&workspace, "big.txt", offset, limit);
        copies += 1;
        let cold_name = format!("cold-{copies}.txt");
        fs::write(directory.path().join(&cold_name), &bytes).expect("write copy");
        let cold = read_text(&workspace, &cold_name, offset, limit)
            .map(|text| text.replace(&cold_name, "big.txt"))
            .map_err(|message| message.replace(&cold_name, "big.txt"));
        assert_eq!(warm.as_ref().err(), cold.as_ref().err(), "offset {offset:?}");
        assert_eq!(warm.ok(), cold.ok(), "offset {offset:?}");
    }
    // A past-end read consumes the whole file, so the NUL byte in the middle makes it binary.
    assert!(
        read_text(&workspace, "big.txt", Some(70_000), Some(3)).is_err(),
        "a NUL in the file makes a past-end read binary"
    );
}

/// Pages through a 50 MB file of numbered lines, 2000 lines at a time, and reports the time it takes.
#[test]
fn pages_through_a_fifty_megabyte_file() {
    let directory = tempfile::tempdir().expect("temporary folder");
    let file: PathBuf = directory.path().join("big.txt");
    let line_count: u64 = 50 * 1024 * 1024 / 101;
    let mut text = String::with_capacity(line_count as usize * 101);
    for index in 1..=line_count {
        text.push_str(&pad_end(&index.to_string(), 100, "x"));
        text.push('\n');
    }
    fs::write(&file, &text).expect("write big file");
    drop(text);
    let workspace = Workspace {
        cwd: directory.path().to_path_buf(),
        location: directory.path().to_path_buf(),
        worktree: directory.path().ancestors().last().map(Path::to_path_buf).unwrap_or_default(),
        home: directory.path().join("home"),
    };
    let recorder = Recorder { asks: RefCell::new(Vec::new()), denied: None };
    let host = NoHost;
    let context = Context { workspace: &workspace, permissions: &recorder, host: &host };
    let started = Instant::now();
    let mut offset = 1_i64;
    let mut pages = 0_u64;
    let mut lines_seen = 0_u64;
    let mut last_line = String::new();
    loop {
        let output = read::read(&context, "big.txt", Some(offset), Some(2000)).expect("page");
        pages += 1;
        let header = output.text.lines().next().unwrap_or_default().to_owned();
        assert!(header.starts_with("Read file big.txt, lines "), "unexpected header: {header}");
        let shown: Vec<&str> = output
            .text
            .lines()
            .skip(1)
            .filter(|line| !line.starts_with("[Output truncated"))
            .collect();
        lines_seen += shown.len() as u64;
        if let Some(line) = shown.last() {
            last_line = (*line).to_owned();
        }
        match output.metadata["truncated"].as_bool() {
            Some(true) => {
                let note = output.text.lines().last().unwrap_or_default();
                let next = note
                    .rsplit(": ")
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches(']')
                    .parse::<i64>();
                offset = next.expect("continuation offset");
            }
            _ => break,
        }
    }
    let elapsed = started.elapsed();
    let megabytes = (line_count * 101) as f64 / (1024.0 * 1024.0);
    println!("paged {pages} pages through {megabytes:.1} MB ({line_count} lines) in {elapsed:.2?}");
    assert_eq!(lines_seen, line_count);
    assert!(last_line.starts_with(&format!("{line_count}: ")), "last line was {last_line}");
}
