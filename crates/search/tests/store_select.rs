//! The settings pick the store: `lancedb` (old name), `local` and the default open the local store; `qdrant` keeps Qdrant.

use yukioshi_search::config::VectorStoreKind;
use yukioshi_search::store::VectorStore;
use yukioshi_search::store::select::{
    StoreChoice, choose_store, local_file_for, open_local_for_settings,
};

#[test]
fn the_settings_choose_the_store() {
    assert_eq!(choose_store(None), StoreChoice::Local);
    assert_eq!(choose_store(Some(VectorStoreKind::Lancedb)), StoreChoice::Local);
    assert_eq!(choose_store(Some(VectorStoreKind::Local)), StoreChoice::Local);
    assert_eq!(choose_store(Some(VectorStoreKind::Qdrant)), StoreChoice::Qdrant);
}

#[test]
fn the_names_parse_from_settings() {
    let parse = |text: &str| serde_json::from_str::<VectorStoreKind>(text).expect("name");
    assert_eq!(parse("\"lancedb\""), VectorStoreKind::Lancedb);
    assert_eq!(parse("\"local\""), VectorStoreKind::Local);
    assert_eq!(parse("\"qdrant\""), VectorStoreKind::Qdrant);
    assert!(serde_json::from_str::<VectorStoreKind>("\"sqlite\"").is_err());
}

#[test]
fn a_lancedb_folder_without_its_moved_file_gives_a_notice_and_still_opens() {
    let dir = tempfile::tempdir().expect("dir");
    let folder = dir.path().join("chunks-index");
    std::fs::create_dir_all(folder.join("chunks.lance")).expect("lance data");
    std::fs::write(folder.join("manifest.json"), "{}").expect("manifest");

    let opened = open_local_for_settings(&folder, "m1", 4).expect("opens");

    let notice = opened.notice.expect("a notice");
    assert!(notice.contains("has not been moved"), "{notice}");
    assert!(local_file_for(&folder).exists(), "the local file is created beside the folder");
    assert_eq!(opened.store.file_hashes().expect("hashes").len(), 0);
}

#[test]
fn the_lancedb_folder_itself_is_not_written() {
    let dir = tempfile::tempdir().expect("dir");
    let folder = dir.path().join("chunks-index");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("manifest.json"), "{}").expect("manifest");
    let before: Vec<_> =
        std::fs::read_dir(&folder).expect("list").map(|e| e.expect("entry").file_name()).collect();

    let opened = open_local_for_settings(&folder, "m1", 4).expect("opens");
    drop(opened);

    let after: Vec<_> =
        std::fs::read_dir(&folder).expect("list").map(|e| e.expect("entry").file_name()).collect();
    assert_eq!(before, after);
}

#[test]
fn a_moved_file_gives_no_notice() {
    let dir = tempfile::tempdir().expect("dir");
    let folder = dir.path().join("chunks-index");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("manifest.json"), "{}").expect("manifest");
    drop(open_local_for_settings(&folder, "m1", 4).expect("first open"));

    let second = open_local_for_settings(&folder, "m1", 4).expect("second open");

    assert!(second.notice.is_none());
}
