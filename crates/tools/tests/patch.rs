//! Golden tests for the patch tool. The expected values were produced by the TypeScript tool
//! (`tests/golden/patch/make.ts`). Each case is replayed on temporary folders, and the model text, the errors, the
//! permission asks, the metadata and the files left behind are compared with the TypeScript results.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use yukioshi_tools::host::{Ask, Denied, Host, Permissions};
use yukioshi_tools::patch::{self, Disk, Storage};
use yukioshi_tools::{Context, ToolOutput, Workspace};

const PATCH_CASES: &str = include_str!("golden/patch/patch-cases.json");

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

    fn allows(&self, _ask: &Ask) -> bool {
        false
    }
}

/// The write hook of the golden cases: a change to another file, made just before a write of the named file.
struct FailingStorage {
    fail_write: Option<String>,
    fail_remove: Option<String>,
    on_write: Option<(String, Value)>,
}

impl Storage for FailingStorage {
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let name = basename(path);
        if self.fail_write.as_deref() == Some(name.as_str()) {
            return Err(io::Error::other("forced write failure"));
        }
        if let Some((when, mutation)) = &self.on_write
            && when == &name
        {
            apply_mutation(mutation);
        }
        Disk.write(path, bytes)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        if self.fail_remove.as_deref() == Some(basename(path).as_str()) {
            return Err(io::Error::other("forced remove failure"));
        }
        Disk.remove(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Disk.rename(from, to)
    }
}

fn basename(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Applies a mutation of the golden cases. Its paths are already expanded to the real folders.
fn apply_mutation(mutation: &Value) {
    let path = PathBuf::from(mutation["path"].as_str().unwrap_or_default());
    match mutation["kind"].as_str() {
        Some("write") => fs::write(&path, mutation["text"].as_str().unwrap_or_default())
            .expect("mutation writes"),
        Some("delete") => fs::remove_file(&path).expect("mutation deletes"),
        Some("symlink") => {
            fs::remove_file(&path).expect("mutation removes the link");
            make_link(&PathBuf::from(mutation["target"].as_str().unwrap_or_default()), &path);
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

/// The files and folders under `dir`, keyed by their placeholder path, in the form the generator writes.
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

fn workspace_at(root: &Path) -> Workspace {
    Workspace {
        cwd: root.to_path_buf(),
        location: root.to_path_buf(),
        worktree: root.ancestors().last().unwrap_or(root).to_path_buf(),
        home: root.join("home"),
    }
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
    let mutation =
        |value: &Value| map_strings(&value["mutate"], &|text| expand(text, &root, &outside));
    let on_ask = setup["onAsk"].as_object().map(|_| {
        (
            setup["onAsk"]["action"].as_str().unwrap_or_default().to_owned(),
            mutation(&setup["onAsk"]),
        )
    });
    let storage = FailingStorage {
        fail_write: setup["failWrite"].as_str().map(str::to_owned),
        fail_remove: setup["failRemove"].as_str().map(str::to_owned),
        on_write: setup["onWrite"].as_object().map(|_| {
            (
                setup["onWrite"]["when"].as_str().unwrap_or_default().to_owned(),
                mutation(&setup["onWrite"]),
            )
        }),
    };
    let workspace = workspace_at(&root);
    let host = TestHost { format: setup["format"].as_str().unwrap_or("none").to_owned() };
    let permissions = Recorder {
        asks: RefCell::new(Vec::new()),
        deny: setup["deny"].as_str().map(str::to_owned),
        on_ask,
    };
    let context = Context { workspace: &workspace, permissions: &permissions, host: &host };
    let patch_text = expand(case["patch"].as_str().unwrap_or_default(), &root, &outside);
    let result = patch::patch_with(&context, &patch_text, &storage);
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
    if metadata != case["metadata"] {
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
fn patch_cases_match_the_typescript_tool() {
    let golden: Value = serde_json::from_str(PATCH_CASES).expect("golden file parses");
    let cases = golden["cases"].as_array().expect("cases are an array");
    assert!(cases.len() >= 180, "the golden file holds {} patch cases", cases.len());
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
fn tool_definition_matches_the_typescript_registry() {
    let golden: Value = serde_json::from_str(PATCH_CASES).expect("golden file parses");
    let definition = &golden["definitions"]["patch"];
    assert_eq!(definition["description"], patch::DESCRIPTION);
    assert_eq!(definition["inputSchema"], patch::parameters());
    assert_eq!(definition["freeform"]["grammar"], patch::GRAMMAR);
}

/// A text of about one megabyte, one line of 52 bytes with its line feed.
fn megabyte_text() -> String {
    let mut text = String::with_capacity(1_050_000);
    let mut row = 0usize;
    while text.len() < 1_000_000 {
        text.push_str(&format!("row {row:08} lorem ipsum dolor sit amet consectetur\n"));
        row += 1;
    }
    text
}

/// Runs one patch on a file in a temporary folder. Returns the time taken and the file afterwards.
fn timed_patch(text: &str, patch_text: &str) -> (Duration, String) {
    let folder = TempDir::new().expect("temporary folder");
    let root = plain(folder.path());
    fs::write(root.join("big.txt"), text).expect("big file is written");
    let workspace = workspace_at(&root);
    let host = TestHost { format: "none".to_owned() };
    let permissions = Recorder { asks: RefCell::new(Vec::new()), deny: None, on_ask: None };
    let context = Context { workspace: &workspace, permissions: &permissions, host: &host };
    let started = Instant::now();
    let output = patch::patch(&context, patch_text).expect("the patch applies");
    let elapsed = started.elapsed();
    assert_eq!(output.text.lines().nth(1), Some("M big.txt"));
    let after = fs::read_to_string(root.join("big.txt")).expect("big file is read");
    (elapsed, after)
}

#[test]
fn one_megabyte_file_is_patched_in_time() {
    let text = megabyte_text();
    let patch_text = "*** Begin Patch\n*** Update File: big.txt\n@@\n-row 00010000 lorem ipsum dolor sit amet consectetur\n+row 10000 changed here\n*** End Patch";
    let (single, after) = timed_patch(&text, patch_text);
    assert_eq!(after.matches("changed here").count(), 1);

    // Fifty hunks spread over the first two thirds of the file, each found after the one before it.
    let mut many = String::from("*** Begin Patch\n*** Update File: big.txt\n");
    for index in 0..50 {
        let row = index * 300;
        many.push_str(&format!(
            "@@\n-row {row:08} lorem ipsum dolor sit amet consectetur\n+ROW {row}\n"
        ));
    }
    many.push_str("*** End Patch");
    let (fifty, after_many) = timed_patch(&text, &many);
    assert_eq!(after_many.matches("ROW ").count(), 50);

    // A pattern that is not in the file is searched for with every comparison, which must still be one pass.
    let missing =
        "*** Begin Patch\n*** Update File: big.txt\n@@\n-no such line anywhere\n+x\n*** End Patch";
    let started = Instant::now();
    let folder = TempDir::new().expect("temporary folder");
    let root = plain(folder.path());
    fs::write(root.join("big.txt"), &text).expect("big file is written");
    let workspace = workspace_at(&root);
    let host = TestHost { format: "none".to_owned() };
    let permissions = Recorder { asks: RefCell::new(Vec::new()), deny: None, on_ask: None };
    let context = Context { workspace: &workspace, permissions: &permissions, host: &host };
    let error = patch::patch(&context, missing).expect_err("the pattern is missing");
    let miss = started.elapsed();
    assert!(
        error
            .message
            .starts_with("patch verification failed: Failed to find expected lines in big.txt")
    );

    eprintln!(
        "1 MB file ({} bytes): one hunk {single:?}, fifty hunks {fifty:?}, missing pattern refused {miss:?}",
        text.len()
    );
    let limit = Duration::from_secs(30);
    assert!(single < limit && fifty < limit && miss < limit, "the patch is too slow");
}

/// Two patches on one file run at the same time. Each must wait for the other, so both changes are kept.
struct Slow;

impl Permissions for Slow {
    fn assert(&self, ask: &Ask) -> Result<(), Denied> {
        if ask.action == "edit" {
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    }

    fn allows(&self, _ask: &Ask) -> bool {
        false
    }
}

#[test]
fn concurrent_patches_on_one_file_are_serialized() {
    let folder = TempDir::new().expect("temporary folder");
    let root = plain(folder.path());
    fs::write(root.join("concurrent.txt"), "one\ntwo\n").expect("file is written");
    let workspace = workspace_at(&root);
    let first = "*** Begin Patch\n*** Update File: concurrent.txt\n@@\n-one\n+ONE\n*** End Patch";
    let second = "*** Begin Patch\n*** Update File: concurrent.txt\n@@\n-two\n+TWO\n*** End Patch";
    let results: Vec<bool> = std::thread::scope(|scope| {
        let handles: Vec<_> = [first, second]
            .into_iter()
            .map(|text| {
                let workspace = &workspace;
                scope.spawn(move || {
                    let host = TestHost { format: "none".to_owned() };
                    let context = Context { workspace, permissions: &Slow, host: &host };
                    patch::patch(&context, text).is_ok()
                })
            })
            .collect();
        handles.into_iter().map(|handle| handle.join().expect("thread finishes")).collect()
    });
    assert_eq!(results, vec![true, true]);
    assert_eq!(
        fs::read_to_string(root.join("concurrent.txt")).expect("file is read"),
        "ONE\nTWO\n"
    );
}

/// Patch texts built from pieces that hold line breaks, markers, signs and characters of several bytes. Whatever
/// they hold, the tool must answer with a result or an error, never a panic.
#[test]
fn malformed_patches_never_panic() {
    let pieces = [
        "*** Begin Patch",
        "*** End Patch",
        "*** Add File: ",
        "*** Update File: ",
        "*** Delete File: ",
        "*** Move to: ",
        "*** End of File",
        "*** Environment ID: x",
        "@@",
        "@@ ",
        "+",
        "-",
        " ",
        "\n",
        "\r\n",
        "\r",
        "\u{feff}",
        "\u{65e5}\u{672c}",
        "\u{1f600}",
        "\u{201c}",
        "\u{a0}",
        "cat <<'EOF'\n",
        "EOF",
        "a.txt",
        "é",
        "",
    ];
    let folder = TempDir::new().expect("temporary folder");
    let root = plain(folder.path());
    fs::write(root.join("a.txt"), "one\n\u{65e5}\n").expect("file is written");
    let workspace = workspace_at(&root);
    let host = TestHost { format: "none".to_owned() };
    let permissions = Recorder { asks: RefCell::new(Vec::new()), deny: None, on_ask: None };
    let context = Context { workspace: &workspace, permissions: &permissions, host: &host };
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    for _ in 0..3000 {
        let mut text = String::new();
        for _ in 0..(1 + state % 14) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            text.push_str(pieces[(state % pieces.len() as u64) as usize]);
        }
        let _ = patch::patch(&context, &text);
        let _ = fs::remove_file(root.join("created.txt"));
    }
}
