//! Port of packages/code-search/test/unreadable.test.ts, for the scanner part only.
//! The engine part (status message and watch mode) belongs to engine.ts, which is not ported yet.
//! Permission bits do not stop root, so the cases that need them are skipped when running as root.

#![cfg(unix)]

mod common;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::Sandbox;
use yukioshi_search::scan::{create_file_filter_with_env, list_files, read_indexable};

fn is_root() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|out| out.stdout.starts_with(b"0"))
}

fn set_mode(path: &std::path::Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("permissions");
}

#[test]
fn a_folder_with_an_unreadable_ignore_file_is_left_out_entirely() {
    if is_root() {
        return;
    }
    let s = Sandbox::new();
    s.write("ok.ts", "export const ok = 1\n");
    s.write("sub/private.ts", "export const key = 1\n");
    s.write("sub/.gitignore", "private.ts\n");
    let ignore = s.root.join("sub").join(".gitignore");
    set_mode(&ignore, 0o000);
    let skipped = RefCell::new(Vec::new());
    let on_skip = |path: &str| skipped.borrow_mut().push(path.to_string());
    let filter = create_file_filter_with_env(&s.root, None, &s.env(), &on_skip).expect("filter");
    let listed = list_files(&s.root, &filter, &on_skip).expect("list");
    set_mode(&ignore, 0o644);
    assert_eq!(listed, vec!["ok.ts"]);
    assert!(skipped.borrow().contains(&"sub".to_string()));
}

/// The TypeScript test deletes a folder between listing and reading. Rust has no hook for that point in the scan,
/// so this covers the same outcome for a folder missing before the read: it is not an error.
#[test]
fn a_folder_that_is_gone_is_not_an_error() {
    let s = Sandbox::new();
    s.write("ok.ts", "export const ok = 1\n");
    s.write("gone/a.ts", "x\n");
    let filter =
        create_file_filter_with_env(&s.root, None, &s.env(), &|_: &str| {}).expect("filter");
    fs::remove_dir_all(s.root.join("gone")).expect("remove");
    assert_eq!(list_files(&s.root, &filter, &|_: &str| {}).expect("list"), vec!["ok.ts"]);
    assert_eq!(read_indexable(&s.root, "gone/a.ts", &|_: &str| {}).expect("read"), None);
}
