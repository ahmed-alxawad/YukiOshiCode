//! Golden tests for the write and edit tools and for the diff helper. The expected values were produced by the
//! TypeScript tools (`tests/golden/write_edit/make.ts`). Each case is replayed on temporary folders, and the model
//! text, the errors, the permission asks, the files left behind and the diff are compared letter for letter.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use yukioshi_tools::diff::{Status, file_diff};
use yukioshi_tools::edit::{self, EditInput};
use yukioshi_tools::host::{Ask, Denied, Host, Permissions};
use yukioshi_tools::write;
use yukioshi_tools::{Context, ToolOutput, Workspace};

const TOOL_CASES: &str = include_str!("golden/write_edit/tool-cases.json");
const DIFF_CASES: &str = include_str!("golden/write_edit/diff-cases.json");

/// The host of the test: no protected places, and a formatter that does what the golden cases name.
struct TestHost {
    format: String,
}

impl Host for TestHost {
    fn protected_reason(&self, _judged: &Path) -> Option<String> {
        None
    }

    fn write_refusal(&self, _absolute: &Path) -> Option<String> {
        None
    }

    fn format(&self, absolute: &Path) -> bool {
        run_formatter(&self.format, absolute)
    }
}

/// The formatters of the golden cases. Each one writes what the TypeScript formatter writes.
fn run_formatter(mode: &str, file: &Path) -> bool {
    let current = fs::read_to_string(file).expect("formatted file is readable");
    let written = match mode {
        "upper" => current.to_uppercase(),
        "strip-bom" => current.strip_prefix('\u{feff}').unwrap_or(&current).to_owned(),
        "add-bom" => format!("\u{feff}\u{feff}{}", current.trim_start_matches('\u{feff}')),
        "modify-false" => {
            fs::write(file, "formatted-on-fail\n").expect("formatter writes");
            return false;
        }
        "trim-trailing" => trim_trailing(&current),
        _ => return false,
    };
    fs::write(file, written).is_ok()
}

/// Removes spaces and tabs at the end of each line, as the regular expression `/[ \t]+$/gm` does.
fn trim_trailing(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.strip_suffix('\n').unwrap_or(line);
            let trimmed = body.trim_end_matches([' ', '\t']);
            match line.ends_with('\n') {
                true => format!("{trimmed}\n"),
                false => trimmed.to_owned(),
            }
        })
        .collect()
}

/// The permissions of the test: every ask is recorded, optionally denied, and optionally followed by a change
/// to the files, as a case that changes its file while the question is open does.
struct Recorder {
    asks: RefCell<Vec<Ask>>,
    deny: Option<String>,
    read_allowed: bool,
    on_ask: Option<(String, Value)>,
}

impl Permissions for Recorder {
    fn assert(&self, ask: &Ask) -> Result<(), Denied> {
        self.asks.borrow_mut().push(ask.clone());
        if let Some((action, mutation)) = &self.on_ask
            && action == ask.action
        {
            apply_mutation(mutation);
        }
        if self.deny.as_deref() == Some(ask.action) {
            return Err(Denied { message: format!("Permission denied: {}", ask.action) });
        }
        Ok(())
    }

    fn allows(&self, ask: &Ask) -> bool {
        ask.action == "read" && self.read_allowed
    }
}

fn apply_mutation(mutation: &Value) {
    let path = PathBuf::from(mutation["path"].as_str().unwrap_or_default());
    match mutation["kind"].as_str() {
        Some("write") => fs::write(&path, mutation["text"].as_str().unwrap_or_default())
            .expect("mutation writes"),
        Some("delete") => fs::remove_file(&path).expect("mutation deletes"),
        Some("symlink") => {
            fs::remove_file(&path).expect("mutation removes the link");
            let target = PathBuf::from(mutation["target"].as_str().unwrap_or_default());
            make_link(&target, &path);
        }
        _ => {}
    }
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symbolic link is created");
}

#[cfg(windows)]
fn make_link(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_file(target, link).expect("symbolic link is created");
}

/// A folder without the `\\?\` prefix Windows adds, so that it matches the paths the tools print.
fn plain(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).expect("temporary folder exists");
    let text = canonical.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => canonical,
    }
}

fn expand(text: &str, root: &Path, outside: &Path) -> String {
    text.replace("<TMP>", &root.to_string_lossy()).replace("<OUT>", &outside.to_string_lossy())
}

fn collapse(text: &str, root: &Path, outside: &Path) -> String {
    text.replace(&*root.to_string_lossy(), "<TMP>").replace(&*outside.to_string_lossy(), "<OUT>")
}

/// Applies `map` to every string inside a JSON value.
fn map_strings(value: &Value, map: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(map(text)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| map_strings(item, map)).collect())
        }
        Value::Object(fields) => Value::Object(
            fields.iter().map(|(key, item)| (key.clone(), map_strings(item, map))).collect(),
        ),
        other => other.clone(),
    }
}

/// Writes one setup entry: a folder, or a file given as text or as base64.
fn write_entry(path: &Path, spec: &Value) {
    if spec.get("dir").is_some() {
        fs::create_dir_all(path).expect("folder is created");
        return;
    }
    let bytes = match (
        spec.get("text").and_then(Value::as_str),
        spec.get("base64").and_then(Value::as_str),
    ) {
        (Some(text), _) => text.as_bytes().to_vec(),
        (None, Some(encoded)) => STANDARD.decode(encoded).expect("base64 setup decodes"),
        _ => panic!("setup entry has neither text nor base64"),
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent folder is created");
    }
    fs::write(path, bytes).expect("setup file is written");
}

/// The files and folders under `dir`, keyed by their placeholder path, in the form the generator writes. Keys are
/// relative to `base`, the folder the placeholder stands for.
fn snapshot(
    dir: &Path,
    base: &Path,
    label: &str,
    root: &Path,
    outside: &Path,
    tree: &mut Map<String, Value>,
) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("folder is readable")
        .map(|entry| entry.expect("entry").path())
        .collect();
    entries.sort();
    for path in entries {
        let relative: Vec<String> = path
            .strip_prefix(base)
            .expect("entry is inside")
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        let key = format!("{label}/{}", relative.join("/"));
        let meta = fs::symlink_metadata(&path).expect("entry metadata");
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&path).expect("link is readable");
            tree.insert(key, json!({ "link": collapse(&target.to_string_lossy(), root, outside) }));
        } else if meta.is_dir() {
            tree.insert(key, json!({ "dir": true }));
            snapshot(&path, base, label, root, outside, tree);
        } else {
            let bytes = fs::read(&path).expect("file is readable");
            tree.insert(key, json!({ "base64": STANDARD.encode(bytes) }));
        }
    }
}

fn asks_json(asks: &[Ask]) -> Value {
    Value::Array(
        asks.iter()
            .map(|ask| {
                json!({
                    "action": ask.action,
                    "resources": ask.resources,
                    "save": ask.save,
                    "metadata": ask.metadata.clone().unwrap_or(Value::Null),
                })
            })
            .collect(),
    )
}

/// Replays one golden case. Returns the differences found, empty when the case matches.
fn replay(case: &Value) -> Vec<String> {
    let name = case["name"].as_str().unwrap_or("?");
    let root_dir = TempDir::new().expect("temporary folder");
    let outside_dir = TempDir::new().expect("temporary folder");
    let root = plain(root_dir.path());
    let outside = plain(outside_dir.path());
    let setup = &case["setup"];
    for (name_in_root, spec) in setup["files"].as_object().into_iter().flatten() {
        write_entry(&root.join(name_in_root), spec);
    }
    for (name_outside, spec) in setup["outside"].as_object().into_iter().flatten() {
        write_entry(&outside.join(name_outside), spec);
    }
    for (link, target) in setup["links"].as_object().into_iter().flatten() {
        let target = PathBuf::from(expand(target.as_str().unwrap_or_default(), &root, &outside));
        make_link(&target, &root.join(link));
    }
    let on_ask = setup["onAsk"].as_object().map(|_| {
        (
            setup["onAsk"]["action"].as_str().unwrap_or_default().to_owned(),
            map_strings(&setup["onAsk"]["mutate"], &|text| expand(text, &root, &outside)),
        )
    });
    let workspace = Workspace {
        cwd: root.clone(),
        location: root.clone(),
        worktree: root.ancestors().last().unwrap_or(&root).to_path_buf(),
        home: root.join("home"),
    };
    let host = TestHost { format: setup["format"].as_str().unwrap_or("none").to_owned() };
    let permissions = Recorder {
        asks: RefCell::new(Vec::new()),
        deny: setup["deny"].as_str().map(str::to_owned),
        read_allowed: setup["readAllowed"].as_bool().unwrap_or(true),
        on_ask,
    };
    let context = Context { workspace: &workspace, permissions: &permissions, host: &host };
    let input = map_strings(&case["input"], &|text| expand(text, &root, &outside));
    let result = match case["tool"].as_str() {
        Some("edit") => {
            let parsed: EditInput = serde_json::from_value(input).expect("edit input parses");
            edit::edit(&context, &parsed)
        }
        _ => write::write(
            &context,
            input["path"].as_str().unwrap_or_default(),
            input["content"].as_str().unwrap_or_default(),
        ),
    };
    let collapse_text = |text: &str| collapse(text, &root, &outside);
    let mut differences = Vec::new();
    let expected_status = case["status"].as_str().unwrap_or_default();
    match &result {
        Ok(output) => {
            check(&mut differences, name, "status", expected_status, "completed");
            check_output(&mut differences, name, output, case, &collapse_text);
        }
        Err(error) => {
            check(&mut differences, name, "status", expected_status, "error");
            let expected = case["error"]["message"].as_str().unwrap_or_default();
            check(&mut differences, name, "error", expected, &collapse_text(&error.message));
        }
    }
    let actual_asks = map_strings(&asks_json(&permissions.asks.borrow()), &collapse_text);
    if actual_asks != case["asks"] {
        differences
            .push(format!("{name}: asks differ: expected {} got {actual_asks}", case["asks"]));
    }
    let mut files = Map::new();
    snapshot(&root, &root, "<TMP>", &root, &outside, &mut files);
    snapshot(&outside, &outside, "<OUT>", &root, &outside, &mut files);
    if Value::Object(files.clone()) != case["files"] {
        differences.push(format!(
            "{name}: files differ: expected {} got {}",
            case["files"],
            Value::Object(files)
        ));
    }
    differences
}

fn check_output(
    differences: &mut Vec<String>,
    name: &str,
    output: &ToolOutput,
    case: &Value,
    collapse_text: &dyn Fn(&str) -> String,
) {
    check(
        differences,
        name,
        "output",
        case["output"].as_str().unwrap_or_default(),
        &collapse_text(&output.text),
    );
    let metadata = map_strings(&output.metadata, collapse_text);
    if metadata != case["metadata"] && !(output.metadata.is_null() && case["metadata"].is_null()) {
        differences
            .push(format!("{name}: metadata differ: expected {} got {metadata}", case["metadata"]));
    }
}

fn check(differences: &mut Vec<String>, name: &str, what: &str, expected: &str, actual: &str) {
    if expected != actual {
        differences.push(format!("{name}: {what} differs: expected {expected:?} got {actual:?}"));
    }
}

#[test]
fn tool_cases_match_the_typescript_tools() {
    let golden: Value = serde_json::from_str(TOOL_CASES).expect("golden file parses");
    let cases = golden["cases"].as_array().expect("cases are an array");
    assert!(cases.len() >= 220, "the golden file holds {} tool cases", cases.len());
    let mut differences = Vec::new();
    for case in cases {
        differences.extend(replay(case));
    }
    assert!(
        differences.is_empty(),
        "{} differences in {} cases:\n{}",
        differences.len(),
        cases.len(),
        differences.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn tool_definitions_match_the_typescript_registry() {
    let golden: Value = serde_json::from_str(TOOL_CASES).expect("golden file parses");
    assert_eq!(golden["definitions"]["write"]["description"], write::DESCRIPTION);
    assert_eq!(golden["definitions"]["write"]["inputSchema"], write::parameters());
    assert_eq!(golden["definitions"]["edit"]["description"], edit::DESCRIPTION);
    assert_eq!(golden["definitions"]["edit"]["inputSchema"], edit::parameters());
}

#[test]
fn diff_helper_matches_the_typescript_helper() {
    let cases: Vec<Value> = serde_json::from_str(DIFF_CASES).expect("golden file parses");
    assert!(cases.len() >= 200, "the golden file holds {} diff cases", cases.len());
    let mut failures = Vec::new();
    for case in &cases {
        let status = if case["status"] == "added" { Status::Added } else { Status::Modified };
        let expected = &case["expect"];
        let actual = file_diff(
            expected["file"].as_str().unwrap_or_default(),
            case["before"].as_str().unwrap_or_default(),
            case["after"].as_str().unwrap_or_default(),
            status,
        );
        if actual.to_value() != *expected {
            failures.push(format!(
                "{:?} -> {:?}: expected {expected} got {}",
                case["before"],
                case["after"],
                actual.to_value()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} diff differences:\n{}",
        failures.len(),
        failures.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// A text of about one megabyte, one line of 49 bytes with its line feed.
fn megabyte_text(line_ending: &str) -> String {
    let mut text = String::with_capacity(1_050_000);
    let mut row = 0usize;
    while text.len() < 1_000_000 {
        text.push_str(&format!("row {row:08} lorem ipsum dolor sit amet consectetur{line_ending}"));
        row += 1;
    }
    text
}

/// Edits one exact line of a large file and returns the time the edit took and the file afterwards. The
/// temporary folder is kept until the end of the test.
fn time_edit(text: &str, old: &str, new: &str) -> (Duration, String) {
    let folder = TempDir::new().expect("temporary folder");
    let root = plain(folder.path());
    fs::write(root.join("big.txt"), text).expect("big file is written");
    let workspace = Workspace {
        cwd: root.clone(),
        location: root.clone(),
        worktree: root.ancestors().last().unwrap_or(&root).to_path_buf(),
        home: root.join("home"),
    };
    let host = TestHost { format: "none".to_owned() };
    let permissions =
        Recorder { asks: RefCell::new(Vec::new()), deny: None, read_allowed: true, on_ask: None };
    let context = Context { workspace: &workspace, permissions: &permissions, host: &host };
    let input = EditInput {
        path: "big.txt".to_owned(),
        old_string: old.to_owned(),
        new_string: new.to_owned(),
        replace_all: None,
    };
    let started = Instant::now();
    let output = edit::edit(&context, &input).expect("the edit applies");
    let elapsed = started.elapsed();
    assert_eq!(output.text.split(" (").next(), Some("Edited big.txt"));
    let after = fs::read_to_string(root.join("big.txt")).expect("big file is read");
    drop(folder);
    (elapsed, after)
}

#[test]
fn one_megabyte_file_is_edited_and_diffed_in_time() {
    let lf = megabyte_text("\n");
    let target = "row 00010000 lorem ipsum dolor sit amet consectetur";
    let old_line = format!("{target}\n");
    let new_line = "row 10000 changed here\n";
    let (lf_elapsed, lf_after) = time_edit(&lf, &old_line, new_line);
    assert_eq!(lf_after.matches("changed here").count(), 1);

    let crlf = megabyte_text("\r\n");
    let (crlf_elapsed, crlf_after) =
        time_edit(&crlf, &format!("{target}\r\n"), "row 10000 changed here\r\n");
    assert_eq!(crlf_after.matches("changed here").count(), 1);

    let started = Instant::now();
    let diff = file_diff("big.txt", &lf, &lf_after, Status::Modified);
    let diff_elapsed = started.elapsed();
    assert_eq!((diff.additions, diff.deletions), (1, 1));

    eprintln!(
        "1 MB file ({} bytes): edit with LF {:?}, edit with CRLF {:?}, diff of one changed line {:?}",
        lf.len(),
        lf_elapsed,
        crlf_elapsed,
        diff_elapsed
    );
    let limit = Duration::from_secs(60);
    assert!(
        lf_elapsed < limit && crlf_elapsed < limit && diff_elapsed < limit,
        "the edit or the diff is too slow"
    );
}
