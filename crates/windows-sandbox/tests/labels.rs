//! The low labels on the writable folders: kept for the next command, removed when other
//! folders are used or on request.
#![cfg(windows)]

mod common;

use common::time_limit::time_limit;
use common::*;
use std::os::windows::process::CommandExt;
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
fn removes_every_label_on_request() {
    let _limit = time_limit("removes_every_label_on_request");
    let fixture = Fixture::new();
    std::fs::write(fixture.inside.join("existing"), "old").unwrap();
    assert_success(&fixture.script("echo x> made & mkdir sub & echo x> sub\\made"));
    let paths = ["", "existing", "made", "sub", "sub\\made"];
    assert!(labelled(&fixture.inside), "the label is kept for the next command");
    release();
    for path in paths {
        assert!(!labelled(&fixture.inside.join(path)), "{path} is still labelled");
    }
}

#[test]
fn labels_a_folder_again_that_was_deleted_and_made_anew() {
    let _limit = time_limit("labels_a_folder_again_that_was_deleted_and_made_anew");
    let fixture = Fixture::new();
    let folder = fixture.outside.join("folder");
    let write = || {
        std::fs::create_dir(&folder).unwrap();
        let output = fixture
            .sandbox(&[&folder], &[], "allow")
            .args(["cmd.exe", "/c", &write_to(&folder.join("file"))])
            .output()
            .unwrap();
        assert_success(&output);
    };
    write();
    std::fs::remove_dir_all(&folder).unwrap();
    write();
}

#[test]
fn keeps_folders_writable_for_the_runs_that_still_use_them() {
    let _limit = time_limit("keeps_folders_writable_for_the_runs_that_still_use_them");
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
    release();

    std::fs::write(fixture.inside.join("go"), "").unwrap();
    assert!(first.wait().unwrap().success());
    assert!(fixture.inside.join("late").exists());
    assert!(sub.join("late").exists());
    release();
    assert!(!labelled(&fixture.inside));
}

#[test]
fn removes_the_label_of_a_run_that_was_killed() {
    let _limit = time_limit("removes_the_label_of_a_run_that_was_killed");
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

/// Ends a session the way a closing or crashing caller does.
fn end(mut session: Child) {
    drop(session.stdin.take());
    assert!(session.wait().unwrap().success());
}

#[test]
fn keeps_the_folders_of_an_idle_session_until_it_ends() {
    let _limit = time_limit("keeps_the_folders_of_an_idle_session_until_it_ends");
    let first = Fixture::new();
    let second = Fixture::new();
    let session = first.hold(&[&first.inside]);
    // Another session runs a command, ends, and cleans up.
    end(second.hold(&[&second.inside]));
    assert_success(&second.script("echo started"));
    release();
    assert!(labelled(&first.inside), "another session removed the label");
    assert!(!labelled(&second.inside));

    end(session);
    assert!(!labelled(&first.inside), "the end of a session removes its labels");
}

#[test]
fn keeps_a_folder_that_two_sessions_share() {
    let _limit = time_limit("keeps_a_folder_that_two_sessions_share");
    let fixture = Fixture::new();
    let first = fixture.hold(&[&fixture.inside]);
    let second = fixture.hold(&[&fixture.inside]);
    end(first);
    assert_success(&fixture.script("echo x> made"));
    assert!(labelled(&fixture.inside));
    end(second);
    assert!(!labelled(&fixture.inside));
}

/// One session's project may lie inside another's.
#[test]
fn keeps_nested_folders_writable_when_the_other_session_ends() {
    let _limit = time_limit("keeps_nested_folders_writable_when_the_other_session_ends");
    let fixture = Fixture::new();
    let sub = fixture.inside.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("file"), "old").unwrap();
    let write = |writable: &Path| {
        fixture
            .sandbox(&[writable], &[], "allow")
            .args(["cmd.exe", "/c", &write_to(&sub.join("file"))])
            .output()
            .unwrap()
    };

    let outer = fixture.hold(&[&fixture.inside]);
    let inner = fixture.hold(&[&sub]);
    end(inner);
    assert_success(&write(&fixture.inside));
    end(outer);

    let outer = fixture.hold(&[&fixture.inside]);
    let inner = fixture.hold(&[&sub]);
    end(outer);
    assert_success(&write(&sub));
    end(inner);
    assert!(!labelled(&sub));
}

#[test]
fn removes_the_labels_of_a_killed_session_at_the_next_cleanup() {
    let _limit = time_limit("removes_the_labels_of_a_killed_session_at_the_next_cleanup");
    let fixture = Fixture::new();
    let mut session = fixture.hold(&[&fixture.inside]);
    session.kill().unwrap();
    session.wait().unwrap();
    assert!(labelled(&fixture.inside), "the control: a killed session leaves its label");
    release();
    assert!(!labelled(&fixture.inside));
}

/// A command controls what is in its writable folders. If one of them pointed elsewhere, the
/// next run would label that place. Windows does not let the command make such a junction; the
/// program refuses one however it came to be.
#[test]
fn refuses_a_writable_folder_that_was_turned_into_a_junction() {
    let _limit = time_limit("refuses_a_writable_folder_that_was_turned_into_a_junction");
    let fixture = Fixture::new();
    let temp = fixture.inside.join("tmp");
    std::fs::create_dir(&temp).unwrap();
    std::fs::write(fixture.outside.join("file"), "old").unwrap();
    let run = |script: &str| {
        fixture
            .sandbox(&[&fixture.inside, &temp], &[], "allow")
            .args(["cmd.exe", "/c", script])
            .output()
            .unwrap()
    };
    let link = format!("mklink /J tmp \"{}\"", fixture.outside.display());
    run(&format!("rmdir /s /q tmp && {link}"));
    assert!(!temp.exists(), "the command made a junction to a folder it was not given");

    assert_success(&unsandboxed(&link, &fixture.inside).output().unwrap());
    let next = run(&format!("del /f /q \"{}\"", fixture.outside.join("file").display()));
    assert_eq!(next.status.code(), Some(125), "{}", text(&next.stderr));
    assert!(!labelled(&fixture.outside));
    assert!(fixture.outside.join("file").exists());
    release();
}

/// Windows starts a program at no higher level than its file, so a program in a labelled
/// folder is limited even when the user starts it. This is a limit of the sandbox.
#[test]
fn limits_a_program_in_a_labelled_folder_until_release() {
    let _limit = time_limit("limits_a_program_in_a_labelled_folder_until_release");
    let fixture = Fixture::new();
    let program = fixture.inside.join("copy.exe");
    let system = std::env::var_os("SystemRoot").expect("SystemRoot");
    std::fs::copy(Path::new(&system).join("System32\\cmd.exe"), &program).unwrap();
    let file = fixture.outside.join("file");
    let write = || {
        let script = format!("/s /c \"{}\"", write_to(&file));
        Command::new(&program).raw_arg(script).status().unwrap();
        file.exists()
    };
    assert_success(&fixture.script("echo started"));
    assert!(!write());
    release();
    assert!(write());
}

/// Labelling walks the whole tree, so this shows what a large project costs.
#[test]
fn labels_a_large_folder_once() {
    let _limit = time_limit("labels_a_large_folder_once");
    let fixture = Fixture::new();
    for folder in 0..200 {
        let folder = fixture.inside.join(folder.to_string());
        std::fs::create_dir(&folder).unwrap();
        for file in 0..100 {
            std::fs::write(folder.join(file.to_string()), "").unwrap();
        }
    }
    let run = || {
        let start = Instant::now();
        assert_success(&fixture.script("echo started"));
        start.elapsed()
    };
    let first = run();
    let second = run();
    println!("with 20000 files the first command took {first:?}, the next {second:?}");
    assert!(second < first / 2);
    release();
}
