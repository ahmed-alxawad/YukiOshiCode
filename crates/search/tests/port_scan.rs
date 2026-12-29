//! Port of packages/code-search/test/scan.test.ts.

mod common;

use std::fs;

use common::Sandbox;
use yukioshi_search::Error;
use yukioshi_search::scan::{
    DEFAULT_EXTENSIONS, MAX_FILE_BYTES, create_file_filter_with_env, list_files,
    normalize_extensions, read_indexable, refused_root,
};

fn listed(sandbox: &Sandbox, extensions: Option<&[&str]>) -> Vec<String> {
    let skip = |_: &str| {};
    let filter = create_file_filter_with_env(&sandbox.root, extensions, &sandbox.env(), &skip)
        .expect("filter");
    list_files(&sandbox.root, &filter, &skip).expect("list")
}

#[test]
fn normalize_adds_dots_lowercases_sorts_and_dedups() {
    assert_eq!(normalize_extensions(&["TS", ".md", "ts", ".Py"]), vec![".md", ".py", ".ts"]);
}

#[test]
fn default_list_covers_code_and_markdown() {
    for ext in [".ts", ".py", ".md"] {
        assert!(DEFAULT_EXTENSIONS.contains(&ext));
    }
    assert!(DEFAULT_EXTENSIONS.len() >= 25);
}

#[test]
fn honours_every_ignore_file_and_always_skips_git_and_node_modules() {
    let s = Sandbox::new();
    s.write(".gitignore", "build/\n");
    s.write(".opencodeignore", "secret.ts\n");
    s.write(".yukioshiignore", "private/\n");
    s.write("src/keep.ts", "export const a = 1\n");
    s.write("build/out.ts", "x\n");
    s.write("secret.ts", "x\n");
    s.write("private/notes.md", "x\n");
    s.write("node_modules/dep/index.ts", "x\n");
    s.write(".git/hooks/pre.ts", "x\n");
    assert_eq!(listed(&s, None), vec!["src/keep.ts"]);
}

#[test]
fn filters_by_the_extension_list_with_or_without_dots() {
    let s = Sandbox::new();
    s.write("a.ts", "x\n");
    s.write("b.py", "x\n");
    s.write("c.txt", "x\n");
    assert_eq!(listed(&s, Some(&["py"])), vec!["b.py"]);
}

#[test]
fn uses_forward_slashes_and_does_not_follow_symlinks() {
    let s = Sandbox::new();
    let outside = tempfile::tempdir().expect("outside folder");
    fs::write(outside.path().join("leak.ts"), "x\n").expect("outside file");
    s.write("dir/inner.ts", "x\n");
    link_dir(outside.path(), &s.root.join("linked"));
    assert_eq!(listed(&s, None), vec!["dir/inner.ts"]);
}

#[cfg(unix)]
fn link_dir(target: &std::path::Path, link: &std::path::Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink");
}

#[cfg(windows)]
fn link_dir(target: &std::path::Path, link: &std::path::Path) {
    std::os::windows::fs::symlink_dir(target, link)
        .expect("symlink (needs developer mode or admin rights)");
}

#[test]
fn refuses_the_filesystem_root() {
    let s = Sandbox::new();
    let root = std::path::Path::new(if cfg!(windows) { "C:\\" } else { "/" });
    let reason = refused_root(root, &s.home).expect("check").expect("refused");
    assert!(reason.contains("filesystem root"));
}

#[test]
fn rejects_an_empty_extension_list() {
    let s = Sandbox::new();
    let result = create_file_filter_with_env(&s.root, Some(&["."]), &s.env(), &|_: &str| {});
    assert!(matches!(result, Err(Error::EmptyExtensions)));
}

#[test]
fn read_returns_the_text_of_a_normal_file() {
    let s = Sandbox::new();
    s.write("a.ts", "hello\n");
    assert_eq!(
        read_indexable(&s.root, "a.ts", &|_: &str| {}).expect("read").as_deref(),
        Some("hello\n")
    );
}

#[test]
fn read_returns_none_for_a_missing_file() {
    let s = Sandbox::new();
    assert_eq!(read_indexable(&s.root, "nope.ts", &|_: &str| {}).expect("read"), None);
}

#[test]
fn read_returns_none_for_a_binary_file() {
    let s = Sandbox::new();
    s.write("bin.dat", [0x41, 0x00, 0x42]);
    assert_eq!(read_indexable(&s.root, "bin.dat", &|_: &str| {}).expect("read"), None);
}

#[test]
fn read_returns_none_for_a_file_over_one_mib() {
    let s = Sandbox::new();
    s.write("big.txt", vec![b'a'; MAX_FILE_BYTES as usize + 1]);
    assert_eq!(read_indexable(&s.root, "big.txt", &|_: &str| {}).expect("read"), None);
}

#[test]
fn read_rejects_a_path_that_escapes_the_root() {
    let s = Sandbox::new();
    assert!(matches!(
        read_indexable(&s.root, "../outside.ts", &|_: &str| {}),
        Err(Error::EscapesRoot(_))
    ));
}

#[test]
fn a_subfolder_rule_applies_only_inside_its_folder_and_deeper_rules_override_it() {
    let s = Sandbox::new();
    s.write("pkg/.gitignore", "*.gen.ts\n");
    s.write("pkg/.kilocodeignore", "!keep.gen.ts\n");
    s.write("pkg/a.gen.ts", "x\n");
    s.write("pkg/keep.gen.ts", "x\n");
    s.write("other/a.gen.ts", "x\n");
    assert_eq!(listed(&s, None), vec!["other/a.gen.ts", "pkg/keep.gen.ts"]);
}

#[test]
fn an_excluded_directory_is_not_entered_and_a_negation_cannot_bring_back_its_files() {
    let s = Sandbox::new();
    s.write(".opencodeignore", "vendor/\n");
    s.write("vendor/.yukioshiignore", "!lib.ts\n");
    s.write("vendor/lib.ts", "x\n");
    s.write("src/main.ts", "x\n");
    let skip = |_: &str| {};
    let filter = create_file_filter_with_env(&s.root, None, &s.env(), &skip).expect("filter");
    assert_eq!(list_files(&s.root, &filter, &skip).expect("list"), vec!["src/main.ts"]);
    assert!(!filter.allows_directory("vendor").expect("check"));
}

#[cfg(unix)]
#[test]
fn read_does_not_read_through_a_folder_that_is_a_link() {
    let s = Sandbox::new();
    let outside = tempfile::tempdir().expect("outside folder");
    fs::write(outside.path().join("config.py"), "key = 'outside the project'\n")
        .expect("outside file");
    link_dir(outside.path(), &s.root.join("vendor"));
    assert_eq!(read_indexable(&s.root, "vendor/config.py", &|_: &str| {}).expect("read"), None);
}

#[test]
fn honours_info_exclude_and_the_default_global_file_which_gitignore_overrides() {
    let s = Sandbox::new();
    s.write(".git/info/exclude", "local.ts\n");
    s.write_home(".config/git/ignore", "global.ts\nkept.ts\n");
    s.write(".gitignore", "!kept.ts\n");
    for name in ["local.ts", "global.ts", "kept.ts", "a.ts"] {
        s.write(name, "x");
    }
    assert_eq!(listed(&s, Some(&[".ts"])), vec!["a.ts", "kept.ts"]);
}

#[test]
fn follows_core_excludes_file_of_the_user_config_and_ignores_that_of_the_project() {
    let s = Sandbox::new();
    s.write_home(".gitconfig", "[core]\n\texcludesFile = \"~/mine\" # comment\n");
    s.write_home("mine", "secret.ts\n");
    s.write(".git/config", "[core]\n\texcludesFile = /nonexistent\n");
    for name in ["secret.ts", "a.ts"] {
        s.write(name, "x");
    }
    assert_eq!(listed(&s, Some(&[".ts"])), vec!["a.ts"]);
}

#[test]
fn finds_info_exclude_from_a_worktree_where_git_is_a_file() {
    let s = Sandbox::new();
    let main = s.root.join("main");
    fs::create_dir_all(&main).expect("main");
    common::write_at(&main, ".git/info/exclude", "tree/private.ts\nprivate.ts\n");
    common::write_at(&main, ".git/worktrees/tree/commondir", "../..\n");
    let tree = s.root.join("tree");
    common::write_at(&tree, ".git", "gitdir: ../main/.git/worktrees/tree\n");
    common::write_at(&tree, "private.ts", "x");
    common::write_at(&tree, "a.ts", "x");
    let skip = |_: &str| {};
    let filter =
        create_file_filter_with_env(&tree, Some(&[".ts"]), &s.env(), &skip).expect("filter");
    assert_eq!(list_files(&tree, &filter, &skip).expect("list"), vec!["a.ts"]);
}

#[test]
fn refuses_the_root_the_home_folder_and_its_parents_but_not_a_project_inside_it() {
    let s = Sandbox::new();
    let home = s.home.join("users").join("me");
    fs::create_dir_all(&home).expect("home");
    let refused = |folder: &std::path::Path| refused_root(folder, &home).expect("check").is_some();
    assert!(refused(&home));
    assert!(refused(home.parent().expect("parent")));
    assert!(!refused(&home.join("project")));
    assert!(!refused(&s.root));
}
