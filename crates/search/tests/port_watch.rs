//! Port of packages/code-search/test/watch.test.ts, on real files in a temporary folder.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use yukioshi_search::error::Error;
use yukioshi_search::watch::{WatchOptions, WorkspaceWatch, watch_workspace};

#[derive(Default)]
struct Seen {
    changed: Mutex<Vec<String>>,
    rescans: Mutex<usize>,
    errors: Mutex<Vec<String>>,
}

struct Running {
    _dir: tempfile::TempDir,
    root: PathBuf,
    seen: Arc<Seen>,
    watch: Option<WorkspaceWatch>,
}

fn start() -> Running {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = fs::canonicalize(dir.path()).expect("real path");
    fs::create_dir_all(root.join("lib")).expect("lib");
    fs::write(root.join("lib/a.ts"), "export const a = 1\n").expect("a.ts");
    let seen = Arc::new(Seen::default());
    let (changed, rescans, errors) = (Arc::clone(&seen), Arc::clone(&seen), Arc::clone(&seen));
    let watch = watch_workspace(WatchOptions {
        root: root.clone(),
        accepts: Box::new(|path| path.ends_with(".ts")),
        accepts_directory: Box::new(|_| true),
        on_change: Box::new(move |paths| changed.changed.lock().expect("changed").extend(paths)),
        on_rescan: Box::new(move || *rescans.rescans.lock().expect("rescans") += 1),
        on_error: Box::new(move |error: Error| {
            errors.errors.lock().expect("errors").push(error.to_string())
        }),
    })
    .expect("watch");
    // Give the operating system a moment to register the watch before the test changes anything.
    thread::sleep(Duration::from_millis(200));
    Running { _dir: dir, root, seen, watch: Some(watch) }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(watch) = self.watch.take() {
            let _ = watch.close();
        }
    }
}

/// Waits up to five seconds for the condition, as the TypeScript test does.
fn until(condition: impl Fn() -> bool) {
    for _ in 0..100 {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn reports_a_changed_source_file() {
    let running = start();
    fs::write(running.root.join("new.ts"), "export const b = 2\n").expect("new.ts");
    until(|| running.seen.changed.lock().expect("changed").iter().any(|p| p == "new.ts"));

    assert!(running.seen.changed.lock().expect("changed").contains(&"new.ts".to_string()));
    assert!(running.seen.errors.lock().expect("errors").is_empty());
}

#[test]
fn asks_for_a_rescan_when_a_directory_is_moved() {
    let running = start();
    fs::rename(running.root.join("lib"), running.root.join("moved")).expect("rename");
    until(|| *running.seen.rescans.lock().expect("rescans") > 0);

    assert!(*running.seen.rescans.lock().expect("rescans") > 0);
}

#[test]
fn asks_for_a_rescan_when_an_ignore_file_changes() {
    let running = start();
    fs::write(running.root.join(".yukioshiignore"), "lib/\n").expect("ignore file");
    until(|| *running.seen.rescans.lock().expect("rescans") > 0);

    assert!(*running.seen.rescans.lock().expect("rescans") > 0);
}

#[test]
fn asks_for_a_rescan_when_a_kilo_code_ignore_file_changes() {
    let running = start();
    fs::write(running.root.join(".kilocodeignore"), "lib/\n").expect("ignore file");
    until(|| *running.seen.rescans.lock().expect("rescans") > 0);

    assert!(*running.seen.rescans.lock().expect("rescans") > 0);
}
