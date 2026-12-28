//! Tests for the glob and grep tools. The golden cases were produced by the TypeScript tools
//! (`tests/golden/search/make.ts`): each one is replayed on temporary folders, and the model text, the metadata,
//! the errors and the permission asks are compared with what TypeScript returned. Where TypeScript's order is not
//! deterministic (ripgrep walks folders in parallel), the lines are compared sorted, and a cut result is compared by
//! its shape: its header, its notice, its count, and that every file it names exists.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use yukioshi_tools::host::{Ask, Denied, Host, Permissions};
use yukioshi_tools::search::{self, GLOB_DESCRIPTION, GREP_DESCRIPTION, GlobInput, GrepInput};
use yukioshi_tools::{Context, ToolError, ToolOutput, Workspace};

const CASES: &str = include_str!("golden/search/search-cases.json");

/// The places the test treats as protected. It follows the rule the TypeScript guards apply to the paths in the
/// golden trees; the real host decides these in the program.
struct TestHost;

impl Host for TestHost {
    fn protected_reason(&self, judged: &Path) -> Option<String> {
        let text = judged.to_string_lossy().replace('\\', "/");
        let segments: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
        let base = segments.last().copied().unwrap_or("");
        let protected_segment = segments
            .iter()
            .any(|part| matches!(*part, ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube"));
        if protected_segment || is_protected_name(base) {
            return Some(format!("refusing to access protected path: {text}"));
        }
        None
    }

    fn write_refusal(&self, _absolute: &Path) -> Option<String> {
        None
    }
}

fn is_protected_name(base: &str) -> bool {
    let env_file = base == ".env" || (base.starts_with(".env.") && !is_env_template(base));
    let names =
        [".npmrc", ".netrc", ".pgpass", "credentials", "credentials.json", "id_rsa", "id_rsa.pub"];
    let suffixes = [".pem", ".p12", ".pfx"];
    env_file || names.contains(&base) || suffixes.iter().any(|suffix| base.ends_with(suffix))
}

fn is_env_template(base: &str) -> bool {
    [".example", ".sample", ".template", ".dist"].iter().any(|suffix| base.ends_with(suffix))
}

/// The permissions of the test: every ask is recorded, and the one named by `deny` is refused the way the
/// TypeScript tests refuse it.
struct Recorder {
    asks: RefCell<Vec<Ask>>,
    deny: Option<String>,
}

impl Permissions for Recorder {
    fn assert(&self, ask: &Ask) -> Result<(), Denied> {
        self.asks.borrow_mut().push(ask.clone());
        if self.deny.as_deref() == Some(ask.action) {
            return Err(Denied { message: format!("Permission denied: {}", ask.action) });
        }
        Ok(())
    }

    fn allows(&self, _ask: &Ask) -> bool {
        false
    }
}

/// The ripgrep program on PATH. The tests use the same binary the TypeScript golden cases used.
fn ripgrep() -> PathBuf {
    let names: &[&str] = if cfg!(windows) { &["rg.exe"] } else { &["rg"] };
    let path = std::env::var_os("PATH").expect("PATH is set");
    for folder in std::env::split_paths(&path) {
        for name in names {
            let candidate = folder.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!("ripgrep (rg) is not on PATH");
}

fn workspace(root: &Path) -> Workspace {
    let filesystem_root = root.ancestors().last().unwrap_or(root).to_path_buf();
    Workspace {
        cwd: root.to_path_buf(),
        location: root.to_path_buf(),
        worktree: filesystem_root,
        home: root.to_path_buf(),
    }
}

fn expand(value: &str, tmp: &Path, out: &Path) -> String {
    value.replace("<TMP>", &tmp.to_string_lossy()).replace("<OUT>", &out.to_string_lossy())
}

/// Replaces the placeholders in every string of a JSON value.
fn expand_json(value: &Value, tmp: &Path, out: &Path) -> Value {
    let text = expand(&value.to_string(), tmp, out);
    serde_json::from_str(&text).expect("expanded JSON parses")
}

/// Writes a tree from the golden file: text, base64 bytes, or a folder.
fn write_tree(root: &Path, tree: &Value) {
    let Some(files) = tree.as_object() else { return };
    for (name, entry) in files {
        let target = root.join(name);
        if entry.get("dir").is_some() {
            fs::create_dir_all(&target).expect("folder is created");
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("parent folder is created");
        }
        let bytes = match (entry.get("text"), entry.get("base64")) {
            (Some(text), _) => text.as_str().unwrap_or_default().as_bytes().to_vec(),
            (None, Some(encoded)) => {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD
                    .decode(encoded.as_str().unwrap_or_default())
                    .expect("golden bytes are base64")
            }
            (None, None) => Vec::new(),
        };
        fs::write(&target, bytes).expect("file is written");
    }
}

/// The result of one call as the golden file records it.
struct Observed {
    result: Result<ToolOutput, ToolError>,
    asks: Vec<Value>,
}

fn call(tool: &str, input: &Value, root: &Path, deny: Option<String>) -> Observed {
    let workspace = workspace(root);
    let recorder = Recorder { asks: RefCell::new(Vec::new()), deny };
    let context = Context { workspace: &workspace, permissions: &recorder, host: &TestHost };
    let binary = ripgrep();
    let result = match tool {
        "glob" => {
            let input: GlobInput =
                serde_json::from_value(input.clone()).expect("golden glob input decodes");
            search::glob(&context, &binary, &input)
        }
        _ => {
            let input: GrepInput =
                serde_json::from_value(input.clone()).expect("golden grep input decodes");
            search::grep(&context, &binary, &input)
        }
    };
    let asks = recorder
        .asks
        .borrow()
        .iter()
        .map(|ask| {
            json!({
                "action": ask.action,
                "resources": ask.resources,
                "save": ask.save,
                "metadata": ask.metadata.clone().unwrap_or(Value::Null),
            })
        })
        .collect();
    Observed { result, asks }
}

/// Lines of glob output, with the notice and the blank line before it taken away when the result was cut.
fn glob_lines(text: &str, truncated: bool) -> (Vec<String>, Option<String>) {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if !truncated {
        return (lines, None);
    }
    let notice = lines.pop();
    lines.pop();
    (lines, notice)
}

/// Compares glob text. Unordered results compare sorted; a cut result compares its count and notice, and checks
/// that each line names a file.
fn same_glob_text(expected: &str, actual: &str, truncated: bool) -> Result<(), String> {
    if expected == actual {
        return Ok(());
    }
    let (want, want_notice) = glob_lines(expected, truncated);
    let (got, got_notice) = glob_lines(actual, truncated);
    if want_notice != got_notice {
        return Err(format!("notice differs: {got_notice:?} vs {want_notice:?}"));
    }
    if truncated {
        if want.len() != got.len() {
            return Err(format!("count differs: {} vs {}", got.len(), want.len()));
        }
        return got
            .iter()
            .all(|line| Path::new(line).is_file())
            .then_some(())
            .ok_or_else(|| "a listed path is not a file".to_owned());
    }
    let (mut want, mut got) = (want, got);
    want.sort();
    got.sort();
    if want == got { Ok(()) } else { Err(format!("lines differ: {got:?} vs {want:?}")) }
}

/// One file's block of grep output: the file name, then its lines up to the next file.
struct Block {
    path: String,
    lines: Vec<String>,
}

/// Splits grep output into its header, its file blocks and its notice. Blank lines that belong to a block stay in
/// it; the blank line that separates blocks is trimmed.
fn grep_parts(text: &str, truncated: bool) -> (String, Vec<Block>, Option<String>) {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let mut notice = None;
    if truncated {
        notice = lines.pop().map(str::to_owned);
        lines.pop();
    }
    let header = lines.first().copied().unwrap_or("").to_owned();
    let mut blocks: Vec<Block> = Vec::new();
    for line in lines.iter().skip(1) {
        let starts_block = !line.is_empty() && !line.starts_with("  ") && line.ends_with(':');
        if starts_block {
            blocks.push(Block { path: line.trim_end_matches(':').to_owned(), lines: Vec::new() });
        } else if let Some(block) = blocks.last_mut() {
            block.lines.push((*line).to_owned());
        }
    }
    for block in &mut blocks {
        while block.lines.last().is_some_and(String::is_empty) {
            block.lines.pop();
        }
    }
    (header, blocks, notice)
}

fn line_count(blocks: &[Block]) -> usize {
    blocks.iter().flat_map(|block| &block.lines).filter(|line| line.starts_with("  Line ")).count()
}

/// Compares grep text. Files may come in any order, so the blocks are sorted by file. A cut result compares its
/// header, its notice and its count of lines, and checks that each file it names exists.
fn same_grep_text(expected: &str, actual: &str, truncated: bool) -> Result<(), String> {
    if expected == actual {
        return Ok(());
    }
    let (want_header, want_blocks, want_notice) = grep_parts(expected, truncated);
    let (got_header, got_blocks, got_notice) = grep_parts(actual, truncated);
    if want_header != got_header || want_notice != got_notice {
        return Err(format!("header or notice differs: {got_header:?} vs {want_header:?}"));
    }
    if truncated {
        if line_count(&want_blocks) != line_count(&got_blocks) {
            return Err("line count differs in a cut result".to_owned());
        }
        return got_blocks
            .iter()
            .all(|block| Path::new(&block.path).is_file())
            .then_some(())
            .ok_or_else(|| "a listed file does not exist".to_owned());
    }
    let mut want: Vec<(String, Vec<String>)> =
        want_blocks.into_iter().map(|b| (b.path, b.lines)).collect();
    let mut got: Vec<(String, Vec<String>)> =
        got_blocks.into_iter().map(|b| (b.path, b.lines)).collect();
    want.sort();
    got.sort();
    if want == got { Ok(()) } else { Err(format!("blocks differ: {got:?} vs {want:?}")) }
}

/// Creates the links of a case: each one points at a place in the placeholder folders.
#[cfg(unix)]
fn make_links(
    links: &serde_json::Map<String, Value>,
    tmp: &Path,
    out: &Path,
) -> Result<(), String> {
    for (name, target) in links {
        let target = expand(target.as_str().unwrap_or_default(), tmp, out);
        std::os::unix::fs::symlink(target, tmp.join(name)).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_links(
    _links: &serde_json::Map<String, Value>,
    _tmp: &Path,
    _out: &Path,
) -> Result<(), String> {
    Ok(())
}

/// Checks a case whose limit decides a different set of files on each run: the cut flag must agree with
/// TypeScript, the count must not pass the limit, and every file named must exist.
fn same_unordered_cut(
    case: &Value,
    expected: &Value,
    output: &ToolOutput,
    glob: bool,
) -> Result<(), String> {
    let truncated = expected["metadata"]["truncated"].as_bool().unwrap_or(false);
    let limit = case["input"]["limit"].as_u64().unwrap_or(u64::MAX);
    let count_key = if glob { "count" } else { "matches" };
    let count = output.metadata[count_key].as_u64().unwrap_or(0);
    if output.metadata["truncated"].as_bool() != Some(truncated) {
        return Err(format!("cut flag differs: {}", output.metadata));
    }
    if count > limit {
        return Err(format!("{count} results pass the limit {limit}"));
    }
    let files_exist = if glob {
        output
            .text
            .lines()
            .filter(|line| {
                *line != "No files found" && !line.is_empty() && !line.starts_with("(Results")
            })
            .all(|line| Path::new(line).is_file())
    } else {
        output
            .text
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(' ') && line.ends_with(':'))
            .all(|line| Path::new(line.trim_end_matches(':')).is_file())
    };
    if files_exist { Ok(()) } else { Err("a listed file does not exist".to_owned()) }
}

/// Replays one golden case and reports the first difference from TypeScript.
fn replay(golden: &Value, case: &Value) -> Result<(), String> {
    let tmp = TempDir::new().map_err(|error| error.to_string())?;
    let out = TempDir::new().map_err(|error| error.to_string())?;
    let tree_name = case["tree"].as_str().unwrap_or_default();
    write_tree(tmp.path(), &golden["trees"][tree_name]);
    write_tree(
        out.path(),
        if case["outside"].is_null() { &Value::Null } else { &golden["outside"] },
    );
    let links = case["links"].as_object().cloned().unwrap_or_default();
    if !links.is_empty() && !cfg!(unix) {
        // Links need the symlink right, which Windows grants apart; these cases are not run there.
        return Ok(());
    }
    make_links(&links, tmp.path(), out.path())?;
    let expected = expand_json(case, tmp.path(), out.path());
    let input = expand_json(&case["input"], tmp.path(), out.path());
    let deny = case["deny"].as_str().map(str::to_owned);
    let observed = call(case["tool"].as_str().unwrap_or_default(), &input, tmp.path(), deny);

    if expected["asks"] != Value::Array(observed.asks.clone()) {
        return Err(format!("asks differ: {:?} vs {:?}", observed.asks, expected["asks"]));
    }
    match (&observed.result, expected["status"].as_str()) {
        (Ok(output), Some("completed")) if case["orderDependent"] == true => {
            same_unordered_cut(case, &expected, output, case["tool"] == "glob")
        }
        (Ok(output), Some("completed")) => {
            let truncated = expected["metadata"]["truncated"].as_bool().unwrap_or(false);
            if output.metadata != expected["metadata"] {
                return Err(format!(
                    "metadata differs: {} vs {}",
                    output.metadata, expected["metadata"]
                ));
            }
            let want = expected["text"].as_str().unwrap_or_default();
            if case["tool"] == "glob" {
                same_glob_text(want, &output.text, truncated)
            } else {
                same_grep_text(want, &output.text, truncated)
            }
        }
        (Err(error), Some("error")) => {
            let want = expected["error"].as_str().unwrap_or_default();
            if error.message == want {
                Ok(())
            } else {
                Err(format!("error differs: {:?} vs {want:?}", error.message))
            }
        }
        (result, _) => {
            Err(format!("status differs: {:?}", result.as_ref().map(|output| output.text.clone())))
        }
    }
}

#[test]
fn golden_cases_match_typescript() {
    let golden: Value = serde_json::from_str(CASES).expect("golden file parses");
    let cases = golden["cases"].as_array().expect("golden cases are a list");
    assert!(cases.len() >= 120, "the golden file holds {} cases", cases.len());
    let mut failures = Vec::new();
    for case in cases {
        if let Err(problem) = replay(&golden, case) {
            failures.push(format!("{}: {problem}", case["name"].as_str().unwrap_or("?")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn descriptions_and_parameters_match_typescript() {
    let golden: Value = serde_json::from_str(CASES).expect("golden file parses");
    assert_eq!(GLOB_DESCRIPTION, golden["definitions"]["glob"]["description"]);
    assert_eq!(GREP_DESCRIPTION, golden["definitions"]["grep"]["description"]);
    assert_eq!(search::glob_parameters(), golden["definitions"]["glob"]["inputSchema"]);
    assert_eq!(search::grep_parameters(), golden["definitions"]["grep"]["inputSchema"]);
}

#[test]
fn protected_files_never_appear_in_results() {
    let tmp = TempDir::new().expect("temporary folder");
    for name in [".env", ".env.local", "id_rsa", "server.pem", "visible.txt", ".npmrc"] {
        fs::write(tmp.path().join(name), "needle\n").expect("file is written");
    }
    let glob_output = call("glob", &json!({ "pattern": "**/*", "hidden": true }), tmp.path(), None);
    let grep_output = call("grep", &json!({ "pattern": "needle" }), tmp.path(), None);
    let listed = glob_output.result.expect("glob runs").text;
    assert_eq!(listed, tmp.path().join("visible.txt").to_string_lossy());
    let matched = grep_output.result.expect("grep runs").text;
    assert!(matched.contains("visible.txt"), "{matched}");
    assert!(
        !matched.contains(".env") && !matched.contains("id_rsa") && !matched.contains("pem"),
        "{matched}"
    );
}

#[test]
fn empty_pattern_and_zero_limit_are_refused() {
    let tmp = TempDir::new().expect("temporary folder");
    let empty = call("grep", &json!({ "pattern": "" }), tmp.path(), None);
    assert_eq!(empty.result.expect_err("refused").message, "Pattern must not be empty");
    let zero = call("glob", &json!({ "pattern": "*", "limit": 0 }), tmp.path(), None);
    assert!(zero.result.is_err());
}

#[cfg(unix)]
#[test]
fn grep_stops_ripgrep_once_the_limit_is_read() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().expect("temporary folder");
    let fake = tmp.path().join("fake-rg");
    let line = r#"{"type":"match","data":{"path":{"text":"a.txt"},"lines":{"text":"needle\n"},"line_number":1,"absolute_offset":0,"submatches":[{"match":{"text":"needle"},"start":0,"end":6}]}}"#;
    fs::write(&fake, format!("#!/bin/sh\nwhile :; do printf '%s\\n' '{line}'; done\n"))
        .expect("script is written");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("script is executable");
    let workspace = workspace(tmp.path());
    let recorder = Recorder { asks: RefCell::new(Vec::new()), deny: None };
    let context = Context { workspace: &workspace, permissions: &recorder, host: &TestHost };
    let input = GrepInput { pattern: "needle".to_owned(), limit: Some(3), ..GrepInput::default() };
    let started = Instant::now();
    let output = search::grep(&context, &fake, &input).expect("the fake search runs");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the search waited for the endless program"
    );
    assert_eq!(output.metadata, json!({ "matches": 3, "truncated": true }));
}

/// A generated tree of 20,000 files, searched with the default limit and with no limit. The times are printed
/// for the report; the test fails only if the answers are wrong or the search is far too slow.
#[test]
fn twenty_thousand_files_are_searched_quickly() {
    let tmp = TempDir::new().expect("temporary folder");
    let started = Instant::now();
    for folder in 0..200 {
        let directory = tmp.path().join(format!("dir{folder:03}"));
        fs::create_dir_all(&directory).expect("folder is created");
        for file in 0..100 {
            fs::write(
                directory.join(format!("file{file:03}.txt")),
                format!("needle {folder} {file}\nplain\n"),
            )
            .expect("file is written");
        }
    }
    eprintln!("created 20000 files in {:?}", started.elapsed());
    let binary = ripgrep();
    let workspace = workspace(tmp.path());
    let recorder = Recorder { asks: RefCell::new(Vec::new()), deny: None };
    let context = Context { workspace: &workspace, permissions: &recorder, host: &TestHost };

    let timed = |label: &str, run: &dyn Fn() -> ToolOutput| {
        let started = Instant::now();
        let output = run();
        eprintln!("{label}: {:?}", started.elapsed());
        output
    };
    let glob_default = timed("glob **/*.txt default limit", &|| {
        search::glob(
            &context,
            &binary,
            &GlobInput { pattern: "**/*.txt".to_owned(), ..GlobInput::default() },
        )
        .expect("glob runs")
    });
    assert_eq!(glob_default.metadata, json!({ "count": 100, "truncated": true }));
    let glob_all = timed("glob **/*.txt limit 20000", &|| {
        search::glob(
            &context,
            &binary,
            &GlobInput {
                pattern: "**/*.txt".to_owned(),
                limit: Some(20_000),
                ..GlobInput::default()
            },
        )
        .expect("glob runs")
    });
    assert_eq!(glob_all.metadata, json!({ "count": 20_000, "truncated": false }));
    let grep_default = timed("grep needle default limit", &|| {
        search::grep(
            &context,
            &binary,
            &GrepInput { pattern: "needle".to_owned(), ..GrepInput::default() },
        )
        .expect("grep runs")
    });
    assert_eq!(grep_default.metadata, json!({ "matches": 100, "truncated": true }));
    let grep_all = timed("grep needle limit 20000", &|| {
        search::grep(
            &context,
            &binary,
            &GrepInput {
                pattern: "needle".to_owned(),
                limit: Some(20_000),
                ..GrepInput::default()
            },
        )
        .expect("grep runs")
    });
    // The answer is 20,000 matches, but the byte budget of the output cuts the text, so the cut flag is set.
    assert_eq!(grep_all.metadata, json!({ "matches": 20_000, "truncated": true }));
    assert!(
        started.elapsed() < Duration::from_secs(120),
        "the timed run took {:?}",
        started.elapsed()
    );
}
