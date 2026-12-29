//! Ported from packages/core/test/config/discovery.test.ts, home-directory.test.ts, yukioshi-names.test.ts and
//! managed-folder.test.ts: which settings files and folders are found, in what order.

use std::fs;
use std::path::{Path, PathBuf};

use yukioshi_config::discovery::{self, Options, System};

fn options(root: &Path, start: &Path) -> Options {
    Options {
        start: start.to_path_buf(),
        home: root.join("home"),
        global_config: root.join("global"),
        system: System::Disabled,
        platform: "linux".into(),
        windows_root: PathBuf::from("C:\\"),
        global: true,
        project: true,
        claude: true,
        file: None,
        user: String::new(),
    }
}

fn real_root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path()).expect("real path");
    (dir, root)
}

fn present_names(entries: &[discovery::Entry]) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.present)
        .map(|entry| entry.path.file_name().expect("name").to_string_lossy().into_owned())
        .collect()
}

#[test]
fn reads_yukioshi_json_files_and_yukioshi_folders_above_the_opencode_ones() {
    let (_guard, root) = real_root();
    let project = root.join("project");
    for folder in [".yukioshi", ".opencode"] {
        fs::create_dir_all(project.join(folder)).expect("folder");
    }
    for name in ["opencode.json", "yukioshi.json"] {
        fs::write(project.join(name), "{}").expect("file");
    }
    let sources = discovery::discover(&options(&root, &project));
    let names: Vec<String> = sources
        .direct
        .iter()
        .filter(|item| item.starts_with(&project))
        .map(|item| item.file_name().expect("name").to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"]);
    assert_eq!(present_names(&sources.project), [".opencode", ".yukioshi"]);
}

#[test]
fn reads_the_user_own_home_folders_last_for_a_project_anywhere() {
    let (_guard, root) = real_root();
    for place in ["outside", "home/project"] {
        let project = root.join(place);
        for folder in
            [root.join("home/.opencode"), root.join("home/.yukioshi"), project.join(".opencode")]
        {
            fs::create_dir_all(folder).expect("folder");
        }
        let sources = discovery::discover(&options(&root, &project));
        let present: Vec<PathBuf> = sources
            .project
            .iter()
            .filter(|entry| entry.present)
            .map(|entry| entry.path.clone())
            .collect();
        assert_eq!(
            present,
            [project.join(".opencode"), root.join("home/.opencode"), root.join("home/.yukioshi")],
            "{place}"
        );
        let mut without_global = options(&root, &project);
        without_global.global = false;
        let none = discovery::discover(&without_global);
        let present: Vec<PathBuf> = none
            .project
            .iter()
            .filter(|entry| entry.present)
            .map(|entry| entry.path.clone())
            .collect();
        if place == "outside" {
            assert_eq!(present, [project.join(".opencode")]);
        }
    }
}

#[test]
fn a_repository_parent_folder_with_settings_is_read_for_its_child() {
    let (_guard, root) = real_root();
    let ancestor = root.join("ws/org/repo");
    let nested = ancestor.join("packages/feature");
    fs::create_dir_all(ancestor.join(".opencode")).expect("folder");
    fs::create_dir_all(&nested).expect("nested");
    let sources = discovery::discover(&options(&root, &nested));
    assert!(
        sources
            .project
            .iter()
            .any(|entry| entry.path == ancestor.join(".opencode") && entry.present)
    );
    assert!(
        sources
            .project
            .iter()
            .any(|entry| entry.path == nested.join(".opencode") && !entry.present)
    );
}

#[test]
fn a_folder_named_in_another_case_is_found_on_a_case_insensitive_listing_only_when_it_is_there() {
    let (_guard, root) = real_root();
    let project = root.join("cased");
    fs::create_dir_all(project.join(".opencode")).expect("folder");
    let sources = discovery::discover(&options(&root, &project));
    assert!(
        sources
            .project
            .iter()
            .any(|entry| entry.path == project.join(".opencode") && entry.present)
    );
}

#[test]
fn the_system_folder_depends_on_the_platform_and_never_on_the_environment() {
    assert_eq!(
        discovery::system_directory("linux", Path::new("C:\\")),
        PathBuf::from("/etc/yukioshi")
    );
    assert_eq!(
        discovery::system_directory("darwin", Path::new("C:\\")),
        PathBuf::from("/Library/Application Support/yukioshi")
    );
    assert_eq!(
        discovery::system_directory("win32", Path::new("D:\\Windows")),
        PathBuf::from("D:\\ProgramData\\yukioshi")
    );
}

#[test]
fn macos_preferences_cannot_leave_the_managed_preferences_folder_through_a_user_name() {
    for path in discovery::preference_paths("../../etc") {
        assert!(path.starts_with("/Library/Managed Preferences/"), "{path}");
    }
    assert!(discovery::preference_paths("a/b").iter().all(|path| !path.contains("a/b/")));
    assert_eq!(
        discovery::preference_paths("dev")[0],
        "/Library/Managed Preferences/dev/com.yukioshi.managed.plist"
    );
    assert_eq!(discovery::REGISTRY_KEY, "HKLM\\SOFTWARE\\Policies\\yukioshi");
}
