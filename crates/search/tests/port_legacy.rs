//! Port of packages/code-search/test/legacy.test.ts. Symbolic link cases run on Unix only.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use yukioshi_search::legacy::{LegacyTarget, find_legacy_index, remove_legacy_index};

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    target: LegacyTarget,
    store: PathBuf,
    cache: PathBuf,
    name: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temporary folder");
    let base = dir.path().to_path_buf();
    let workspace = base.join("my-project");
    let data_directory = base.join("data");
    let storage_dir = data_directory.join("indexing").join("project").join("key");
    // Recomputed here on purpose, so the test checks the old naming rule and not the module's helpers.
    let hash: String = Sha256::digest(workspace.to_string_lossy().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = format!("my-project-{}", &hash[..16]);
    let store = storage_dir.join("lancedb").join(&name);
    let cache = storage_dir.join(format!("roo-index-cache-{hash}.json"));
    let target = LegacyTarget {
        workspace,
        data_directory,
        storage_dir,
        lancedb_directory: None,
        qdrant: false,
    };
    Fixture { _dir: dir, base, target, store, cache, name }
}

fn file(path: &Path) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, "x").expect("file");
}

#[test]
fn deletes_exactly_the_old_store_and_cache_file_of_this_project() {
    let f = fixture();
    let neighbours = [
        f.target.storage_dir.join("v2").join("manifest.json"),
        f.target.storage_dir.join("lancedb").join("other-0123456789abcdef").join("data"),
        f.target.storage_dir.join("roo-index-cache-other.json"),
        f.target.storage_dir.join("notes.txt"),
        f.target
            .data_directory
            .join("indexing")
            .join("project")
            .join("another-key")
            .join("lancedb")
            .join(&f.name)
            .join("data"),
    ];
    file(&f.store.join("data"));
    file(&f.cache);
    for path in &neighbours {
        file(path);
    }
    let removed = remove_legacy_index(&f.target).expect("remove");
    assert_eq!(removed.removable, vec![f.store.clone(), f.cache.clone()]);
    assert!(removed.kept.is_empty());
    assert!(!f.store.exists());
    assert!(!f.cache.exists());
    for path in &neighbours {
        assert!(path.exists(), "{} was deleted", path.display());
    }
}

#[test]
fn never_deletes_from_a_lancedb_directory_the_person_chose_even_inside_the_data_folder() {
    let f = fixture();
    for chosen in [f.base.join("mine"), f.target.data_directory.join("mine")] {
        file(&chosen.join(&f.name).join("data"));
        let mut target = f.target.clone();
        target.lancedb_directory = Some(chosen.clone());
        let result = remove_legacy_index(&target).expect("remove");
        assert!(result.removable.is_empty());
        assert_eq!(
            result.kept,
            vec![format!("{} (in your lancedb.directory)", chosen.join(&f.name).display())]
        );
        assert!(chosen.join(&f.name).join("data").exists());
    }
}

#[cfg(unix)]
#[test]
fn deletes_nothing_reached_through_a_link_at_any_level() {
    let f = fixture();
    let levels = [
        f.target.data_directory.join("indexing"),
        f.target.data_directory.join("indexing").join("project"),
        f.target.storage_dir.clone(),
        f.target.storage_dir.join("lancedb"),
        f.store.clone(),
    ];
    for (index, link) in levels.iter().enumerate() {
        let outside = f.base.join(format!("outside-{index}"));
        let behind = outside.join(link_tail(link, &f.store));
        file(&behind.join("data"));
        fs::create_dir_all(link.parent().expect("parent")).expect("folder");
        std::os::unix::fs::symlink(&outside, link).expect("symlink");
        let result = remove_legacy_index(&f.target).expect("remove");
        assert!(result.removable.is_empty());
        assert!(!result.kept.is_empty());
        assert!(behind.join("data").exists());
        fs::remove_dir_all(&f.target.data_directory).expect("clean");
    }
}

/// The part of the store path below `link`, so the test can build the same path behind the link.
#[cfg(unix)]
fn link_tail(link: &Path, store: &Path) -> PathBuf {
    store.strip_prefix(link).expect("under link").to_path_buf()
}

#[cfg(unix)]
#[test]
fn a_link_inside_the_old_store_is_removed_without_touching_what_it_points_to() {
    let f = fixture();
    let precious = f.base.join("precious").join("keep.txt");
    file(&precious);
    fs::create_dir_all(&f.store).expect("store");
    std::os::unix::fs::symlink(precious.parent().expect("parent"), f.store.join("link"))
        .expect("symlink");
    remove_legacy_index(&f.target).expect("remove");
    assert!(!f.store.exists());
    assert!(precious.exists());
}

#[test]
fn deletes_nothing_when_the_project_folder_is_outside_the_data_folder() {
    let f = fixture();
    let storage = f.base.join("elsewhere");
    let mut target = f.target.clone();
    target.storage_dir = storage.clone();
    file(&storage.join("lancedb").join(&f.name).join("data"));
    let result = remove_legacy_index(&target).expect("remove");
    assert!(result.removable.is_empty());
    assert!(storage.join("lancedb").join(&f.name).join("data").exists());
}

#[test]
fn only_names_the_old_qdrant_collection_and_only_when_there_was_an_old_index() {
    let f = fixture();
    let mut target = f.target.clone();
    target.qdrant = true;
    assert_eq!(find_legacy_index(&target).expect("find"), Default::default());
    file(&f.cache);
    let result = find_legacy_index(&target).expect("find");
    assert_eq!(result.kept, vec![format!("Qdrant collection ws-{}", &f.name[f.name.len() - 16..])]);
}
