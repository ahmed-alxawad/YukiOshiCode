//! Replays the folder trees in golden/scan.json, made by golden/make.ts from the TypeScript scanner.
//! Each tree is written to a temporary folder, then listed and read; the results must equal the TypeScript ones.

use std::cell::RefCell;
use std::fs;
use std::path::Path;

use serde::Deserialize;
use yukioshi_search::git_excludes::GitEnv;
use yukioshi_search::scan::{create_file_filter_with_env, list_files, read_indexable};

#[derive(Deserialize)]
struct Golden {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: usize,
    extensions: Option<Vec<String>>,
    dirs: Vec<String>,
    files: Vec<File>,
    #[serde(rename = "globalIgnore")]
    global_ignore: Option<String>,
    #[serde(rename = "infoExclude")]
    info_exclude: Option<String>,
    expect: Expect,
}

#[derive(Deserialize)]
struct File {
    path: String,
    hex: String,
}

#[derive(Deserialize)]
struct Expect {
    listed: Vec<String>,
    skipped: Vec<String>,
    reads: std::collections::BTreeMap<String, Option<String>>,
}

fn decode_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// The fake home is the sandbox folder itself, which is an ancestor of the project. The search for a git repository
/// stops at home, so nothing above the sandbox (a repository, its excludes) can change the result.
fn write_tree(base: &Path, case: &Case) {
    let root = base.join("project");
    let home = base;
    fs::create_dir_all(&root).expect("project folder");
    for dir in &case.dirs {
        fs::create_dir_all(root.join(dir)).expect("folder");
    }
    for file in &case.files {
        let target = root.join(&file.path);
        fs::create_dir_all(target.parent().expect("parent")).expect("folder");
        fs::write(target, decode_hex(&file.hex)).expect("file");
    }
    if let Some(text) = &case.global_ignore {
        let dir = home.join(".config").join("git");
        fs::create_dir_all(&dir).expect("git config folder");
        fs::write(dir.join("ignore"), text).expect("global ignore");
    }
    if let Some(text) = &case.info_exclude {
        let dir = root.join(".git").join("info");
        fs::create_dir_all(&dir).expect("git folder");
        fs::write(dir.join("exclude"), text).expect("info exclude");
    }
}

#[test]
fn golden_trees_match_the_typescript_scanner() {
    let golden: Golden =
        serde_json::from_str(include_str!("golden/scan.json")).expect("golden file");
    assert!(golden.cases.len() >= 200, "the golden set must hold at least 200 trees");
    let base = tempfile::tempdir().expect("temporary folder");
    let mut failures = Vec::new();
    for case in &golden.cases {
        let tree = base.path().join(format!("tree-{}", case.id));
        write_tree(&tree, case);
        let env = GitEnv { home: tree.clone(), xdg_config_home: None, git_config_global: None };
        let skipped = RefCell::new(Vec::new());
        let on_skip = |path: &str| skipped.borrow_mut().push(path.to_string());
        let extensions: Option<Vec<&str>> =
            case.extensions.as_ref().map(|list| list.iter().map(String::as_str).collect());
        let root = tree.join("project");
        let filter = create_file_filter_with_env(&root, extensions.as_deref(), &env, &on_skip)
            .expect("filter");
        let listed = list_files(&root, &filter, &on_skip).expect("list");
        let mut reads = std::collections::BTreeMap::new();
        for file in &case.files {
            let text = read_indexable(&root, &file.path, &on_skip).expect("read");
            reads.insert(file.path.clone(), text);
        }
        if listed != case.expect.listed {
            failures.push(format!(
                "tree {} listed: got {listed:?} want {:?}",
                case.id, case.expect.listed
            ));
        } else if *skipped.borrow() != case.expect.skipped || reads != case.expect.reads {
            failures.push(format!("tree {} skipped or reads differ", case.id));
        }
    }
    assert!(failures.is_empty(), "trees that differ from TypeScript: {failures:#?}");
}
