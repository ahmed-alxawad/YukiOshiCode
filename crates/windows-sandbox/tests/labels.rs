//! The low labels on the writable folders: there while a command runs, gone afterwards.
#![cfg(windows)]

mod common;

use common::*;
use std::path::Path;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

fn labelled(path: &Path) -> bool {
    let output = Command::new("icacls").arg(path).output().unwrap();
    assert_success(&output);
    text(&output.stdout).contains("Mandatory Label")
}

fn wait_for(file: &Path) {
    let start = Instant::now();
    while !file.exists() {
        assert!(start.elapsed() < Duration::from_secs(30), "{} never appeared", file.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Writes `started`, waits until `go` exists, then writes `late` here and in `sub`.
fn long_run(fixture: &Fixture) -> Child {
    let script = "echo x> started& (for /l %i in (1,1,60) do @if not exist go \
                  ping -n 2 127.0.0.1 >NUL) & echo x> late& echo x> sub\\late";
    let child = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .args(["cmd.exe", "/c", script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&fixture.inside.join("started"));
    child
}

#[test]
fn leaves_no_label_behind() {
    let fixture = Fixture::new();
    std::fs::write(fixture.inside.join("existing"), "old").unwrap();
    assert_success(&fixture.script("echo x> made & mkdir sub & echo x> sub\\made"));
    for path in ["", "existing", "made", "sub", "sub\\made"] {
        assert!(!labelled(&fixture.inside.join(path)), "{path} is still labelled");
    }
}

#[test]
fn keeps_folders_writable_for_the_runs_that_still_use_them() {
    let fixture = Fixture::new();
    let sub = fixture.inside.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let mut first = long_run(&fixture);

    // One run on the same folder and one on a folder inside it start and end meanwhile.
    assert_success(&fixture.script("echo x> second"));
    let third = fixture
        .sandbox(&[&sub], &[], "allow")
        .args(["cmd.exe", "/c", "echo x> sub\\third"])
        .output()
        .unwrap();
    assert_success(&third);

    std::fs::write(fixture.inside.join("go"), "").unwrap();
    assert!(first.wait().unwrap().success());
    assert!(fixture.inside.join("late").exists());
    assert!(sub.join("late").exists());
    assert!(!labelled(&fixture.inside));
}

#[test]
fn removes_the_label_of_a_run_that_was_killed() {
    let fixture = Fixture::new();
    std::fs::create_dir(fixture.inside.join("sub")).unwrap();
    let mut killed = long_run(&fixture);
    killed.kill().unwrap();
    killed.wait().unwrap();
    assert!(labelled(&fixture.inside), "the control: a running command's folder is labelled");

    let other = fixture
        .sandbox(&[&fixture.outside], &[], "allow")
        .args(["cmd.exe", "/c", "echo started"])
        .output()
        .unwrap();
    assert_success(&other);
    assert!(!labelled(&fixture.inside));
}

/// Labelling walks the whole tree, so this shows what each command costs in a large project.
#[test]
fn labels_a_large_folder_in_reasonable_time() {
    let fixture = Fixture::new();
    for folder in 0..200 {
        let folder = fixture.inside.join(folder.to_string());
        std::fs::create_dir(&folder).unwrap();
        for file in 0..100 {
            std::fs::write(folder.join(file.to_string()), "").unwrap();
        }
    }
    let start = Instant::now();
    assert_success(&fixture.script("echo started"));
    println!("a command in a folder with 20000 files took {:?}", start.elapsed());
    assert!(start.elapsed() < Duration::from_secs(120));
}
