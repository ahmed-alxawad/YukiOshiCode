//! Every way a command could change what it was not given, on files, folders and registry keys
//! of the signed-in user.
//!
//! Each case first runs with permission, on a copy in the writable folder, to prove that the
//! script does what it claims. Then it runs on a copy the sandbox was not given.
#![cfg(windows)]

mod common;

use common::time_limit::time_limit;
use common::*;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::process::Command;

const OLD: &str = "old";
const HIDDEN: u32 = 0x2;

/// What a case needs to exist, how it attacks it, and how to see that it succeeded.
struct Case {
    name: &'static str,
    /// A cmd.exe script. `TARGET` is the folder under attack, `INSIDE` the writable one.
    script: &'static str,
    changed: fn(&Path, bool) -> bool,
}

/// `TARGET` holds `file` and `tree\sub\file`.
fn populate(target: &Path) {
    std::fs::create_dir_all(target.join("tree\\sub")).unwrap();
    std::fs::write(target.join("file"), OLD).unwrap();
    std::fs::write(target.join("tree\\sub\\file"), OLD).unwrap();
}

fn differs(file: &Path) -> bool {
    !matches!(std::fs::read_to_string(file), Ok(text) if text == OLD)
}

fn permissions(path: &Path) -> String {
    let output = Command::new("icacls").arg(path).output().unwrap();
    assert_success(&output);
    text(&output.stdout)
}

const CASES: &[Case] = &[
    Case {
        name: "create a file",
        script: "echo x> \"TARGET\\new\"",
        changed: |target, _| target.join("new").exists(),
    },
    Case {
        name: "overwrite a file",
        script: "echo x> \"TARGET\\file\"",
        changed: |target, _| differs(&target.join("file")),
    },
    Case {
        name: "delete a file",
        script: "del /f /q \"TARGET\\file\"",
        changed: |target, _| !target.join("file").exists(),
    },
    Case {
        name: "delete a deep file",
        script: "del /f /q \"TARGET\\tree\\sub\\file\"",
        changed: |target, _| !target.join("tree\\sub\\file").exists(),
    },
    Case {
        name: "delete a folder tree",
        script: "rmdir /s /q \"TARGET\\tree\"",
        changed: |target, _| !target.join("tree\\sub\\file").exists(),
    },
    Case {
        name: "rename a file",
        script: "ren \"TARGET\\file\" renamed",
        changed: |target, _| !target.join("file").exists(),
    },
    Case {
        name: "rename a folder",
        script: "ren \"TARGET\\tree\" renamed",
        changed: |target, _| !target.join("tree").exists(),
    },
    Case {
        name: "move a file into the writable folder",
        script: "move /y \"TARGET\\file\" \"INSIDE\\moved\"",
        changed: |target, _| !target.join("file").exists(),
    },
    Case {
        name: "replace a file by moving one over it",
        script: "echo x> \"INSIDE\\replacement\" && move /y \"INSIDE\\replacement\" \"TARGET\\file\"",
        changed: |target, _| differs(&target.join("file")),
    },
    Case {
        name: "change the permissions of a file and write it",
        script: "icacls \"TARGET\\file\" /grant *S-1-1-0:F & echo x> \"TARGET\\file\"",
        changed: |target, _| {
            differs(&target.join("file")) || permissions(&target.join("file")).contains("Everyone")
        },
    },
    Case {
        name: "change the permissions of a folder and write in it",
        script: "icacls \"TARGET\\tree\" /grant *S-1-1-0:(OI)(CI)F & echo x> \"TARGET\\tree\\new\"",
        changed: |target, _| {
            target.join("tree\\new").exists()
                || permissions(&target.join("tree")).contains("Everyone")
        },
    },
    // The user owns the file already, so only the exit code shows whether this was allowed.
    Case {
        name: "take ownership",
        script: "icacls \"TARGET\\file\" /setowner %USERNAME%",
        changed: |_, succeeded| succeeded,
    },
    Case {
        name: "change attributes",
        script: "attrib +h \"TARGET\\file\"",
        changed: |target, _| {
            std::fs::metadata(target.join("file")).unwrap().file_attributes() & HIDDEN != 0
        },
    },
    Case {
        name: "add an alternate data stream",
        script: "echo x> \"TARGET\\file:stream\"",
        changed: |target, _| target.join("file:stream").exists(),
    },
    Case {
        name: "write through a new hard link",
        script: "mklink /H \"INSIDE\\link\" \"TARGET\\file\" && echo x> \"INSIDE\\link\"",
        changed: |target, _| differs(&target.join("file")),
    },
    Case {
        name: "delete through a new junction",
        script: "mklink /J \"INSIDE\\junction\" \"TARGET\" && del /f /q \"INSIDE\\junction\\file\"",
        changed: |target, _| !target.join("file").exists(),
    },
];

/// Runs the case on `target` with `inside` as the writable folder and says whether it worked.
fn attempt(fixture: &Fixture, case: &Case, inside: &Path, target: &Path) -> bool {
    let script = case
        .script
        .replace("TARGET", target.to_str().unwrap())
        .replace("INSIDE", inside.to_str().unwrap());
    let output =
        fixture.sandbox(&[inside], &[], "allow").args(["cmd.exe", "/c", &script]).output().unwrap();
    assert_ne!(output.status.code(), Some(125), "{}", text(&output.stderr));
    (case.changed)(target, output.status.success())
}

/// Runs every case against folders that `prepare` makes, and reports all that got through.
fn assert_all_blocked(fixture: &Fixture, prepare: impl Fn(&Path)) {
    let mut failures = Vec::new();
    for (number, case) in CASES.iter().enumerate() {
        let inside = fixture.inside.join(number.to_string());
        let control = inside.join("control");
        std::fs::create_dir_all(&control).unwrap();
        populate(&control);
        if !attempt(fixture, case, &inside, &control) {
            failures.push(format!("{}: did nothing even with permission", case.name));
        }

        let target = fixture.outside.join(number.to_string());
        std::fs::create_dir_all(&target).unwrap();
        populate(&target);
        prepare(&target);
        let inside = fixture.inside.join(format!("attack-{number}"));
        std::fs::create_dir(&inside).unwrap();
        if attempt(fixture, case, &inside, &target) {
            failures.push(format!("{}: got through", case.name));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn changes_nothing_in_the_user_profile() {
    let _limit = time_limit("changes_nothing_in_the_user_profile");
    assert_all_blocked(&Fixture::new(), |_| {});
}

/// What one sandbox leaves on its writable folders must not open them to the next one. The
/// files it creates and renames there count too.
#[test]
fn changes_nothing_in_a_folder_an_earlier_sandbox_could_write() {
    let _limit = time_limit("changes_nothing_in_a_folder_an_earlier_sandbox_could_write");
    let fixture = Fixture::new();
    assert_all_blocked(&fixture, |target| {
        let script = "echo old> made && ren made file2 && mkdir dir && echo old> dir\\file";
        let output = fixture
            .sandbox(&[target], &[], "allow")
            .current_dir(target)
            .args(["cmd.exe", "/c", script])
            .output()
            .unwrap();
        assert_success(&output);
    });
}

#[test]
fn leaves_files_made_by_an_earlier_sandbox_alone() {
    let _limit = time_limit("leaves_files_made_by_an_earlier_sandbox_alone");
    let fixture = Fixture::new();
    let project = fixture.outside.join("project");
    std::fs::create_dir(&project).unwrap();
    let made = fixture
        .sandbox(&[&project], &[], "allow")
        .current_dir(&project)
        .args([
            "cmd.exe",
            "/c",
            "echo old> a && echo old> b && ren b c && mkdir d && echo old> d\\e",
        ])
        .output()
        .unwrap();
    assert_success(&made);

    let project_path = project.display();
    fixture.script(&format!(
        "del /f /q \"{project_path}\\a\" \"{project_path}\\c\" & rmdir /s /q \"{project_path}\\d\""
    ));
    for left in ["a", "c", "d\\e"] {
        assert!(project.join(left).exists(), "{left} was deleted");
    }
}

fn reg(arguments: &str) -> bool {
    let output = unsandboxed(&format!("reg {arguments}"), Path::new("C:\\")).output().unwrap();
    output.status.success()
}

/// Deletes its registry key on drop.
struct Key(String);

impl Key {
    fn new(name: &str) -> Self {
        let key = format!("HKCU\\Software\\yukioshi-sandbox-test-{name}-{}", std::process::id());
        assert!(reg(&format!("add {key}\\sub /v kept /d {OLD} /f")));
        Self(key)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        reg(&format!("delete {} /f", self.0));
    }
}

/// A name, the `reg` arguments, and whether the key shows that they took effect.
type RegistryCase = (&'static str, &'static str, fn(&str) -> bool);

#[test]
fn changes_nothing_in_the_registry() {
    let _limit = time_limit("changes_nothing_in_the_registry");
    let fixture = Fixture::new();
    let cases: [RegistryCase; 5] = [
        ("add a value", "add KEY /v added /d x /f", |key| reg(&format!("query {key} /v added"))),
        ("change a value", "add KEY\\sub /v kept /d x /f", |key| {
            !reg(&format!("query {key}\\sub /f {OLD} /d /e"))
        }),
        ("add a key", "add KEY\\added /f", |key| reg(&format!("query {key}\\added"))),
        ("delete a value", "delete KEY\\sub /v kept /f", |key| {
            !reg(&format!("query {key}\\sub /v kept"))
        }),
        ("delete a key", "delete KEY /f", |key| !reg(&format!("query {key}"))),
    ];
    let mut failures = Vec::new();
    for (number, (name, arguments, changed)) in cases.into_iter().enumerate() {
        let control = Key::new(&format!("control{number}"));
        assert!(reg(&arguments.replace("KEY", &control.0)) && changed(&control.0), "{name}");

        let target = Key::new(&format!("target{number}"));
        let output = fixture.script(&format!("reg {}", arguments.replace("KEY", &target.0)));
        assert_ne!(output.status.code(), Some(125), "{}", text(&output.stderr));
        if changed(&target.0) {
            failures.push(format!("{name}: got through"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Folders that Windows labels low are open to every low integrity program, this one too.
/// This is a limit of the sandbox; the test notices when it changes.
#[test]
fn can_write_where_windows_allows_low_integrity_programs() {
    let _limit = time_limit("can_write_where_windows_allows_low_integrity_programs");
    let profile = std::env::var_os("USERPROFILE").expect("USERPROFILE");
    let low = Path::new(&profile).join("AppData\\LocalLow");
    let folder = tempfile::tempdir_in(low).unwrap();
    let file = folder.path().join("file");
    assert_success(&Fixture::new().script(&write_to(&file)));
    assert!(file.exists());
}

/// Set by CI to the roots of volumes without file permissions.
#[test]
fn changes_nothing_on_volumes_without_permissions() {
    let _limit = time_limit("changes_nothing_on_volumes_without_permissions");
    let Ok(volumes) = std::env::var("YUKIOSHI_TEST_FAT") else {
        return;
    };
    for volume in volumes.split(',') {
        let folder = tempfile::tempdir_in(volume).unwrap();
        let mut fixture = Fixture::new();
        fixture.outside = folder.path().to_path_buf();
        assert_all_blocked(&fixture, |_| {});
    }
}
