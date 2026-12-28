//! The service registration file: content, rights and removal. Every test uses its own temporary folder.
use yukioshi_server::service_file::{self, Registration};

fn sample(id: &str, pid: u32) -> Registration {
    Registration {
        id: id.to_owned(),
        version: "0.6.0".to_owned(),
        url: "http://127.0.0.1:4096".to_owned(),
        pid,
        password: "made-up-password-0001".to_owned(),
    }
}

#[test]
fn the_file_holds_the_typescript_fields_in_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("service.json");
    service_file::write(&path, &sample("abc", 4242)).expect("write");
    let text = std::fs::read_to_string(&path).expect("read");
    assert_eq!(
        text,
        "{\"id\":\"abc\",\"version\":\"0.6.0\",\"url\":\"http://127.0.0.1:4096\",\"pid\":4242,\"password\":\"made-up-password-0001\"}"
    );
    let found = service_file::read(&path).expect("parse");
    assert_eq!(found, sample("abc", 4242));
    let leftovers: Vec<_> = std::fs::read_dir(dir.path()).expect("list").flatten().collect();
    assert_eq!(leftovers.len(), 1, "no temporary file is left behind");
}

#[test]
fn a_new_write_replaces_the_old_registration() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("service.json");
    service_file::write(&path, &sample("first", 1)).expect("first");
    service_file::write(&path, &sample("second", 2)).expect("second");
    assert_eq!(service_file::read(&path).expect("read").id, "second");
}

#[cfg(unix)]
#[test]
fn the_file_is_created_with_mode_0600_and_never_wider() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("service.json");
    service_file::write(&path, &sample("abc", 7)).expect("write");
    let mode = std::fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn removal_happens_only_while_the_file_is_ours() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("service.json");
    let ours = sample("mine", 10);
    service_file::write(&path, &ours).expect("write");
    let theirs = sample("other", 11);
    assert!(
        !service_file::remove_if_owned(&path, &theirs).expect("check"),
        "another server's file stays"
    );
    assert!(path.exists());
    assert!(
        service_file::remove_if_owned(&path, &ours).expect("remove"),
        "our own file is removed"
    );
    assert!(!path.exists());
}

#[test]
fn a_missing_or_corrupt_file_is_left_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("service.json");
    assert!(!service_file::remove_if_owned(&path, &sample("x", 1)).expect("missing"));
    std::fs::write(&path, "not json").expect("write corrupt");
    assert!(!service_file::remove_if_owned(&path, &sample("x", 1)).expect("corrupt"));
    assert!(path.exists());
}

#[test]
fn random_ids_are_32_hex_characters_and_differ() {
    let first = service_file::random_id().expect("id");
    let second = service_file::random_id().expect("id");
    assert_eq!(first.len(), 32);
    assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(first, second);
}
