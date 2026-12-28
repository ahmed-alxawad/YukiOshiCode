//! What the sandbox blocks and what still works, on real Windows.
//!
//! Every "blocked" case has a control that does the same thing with permission, so that a
//! command which fails for another reason cannot pass for a block.
#![cfg(windows)]

mod common;

use common::time_limit::time_limit;
use common::*;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;

#[test]
fn writes_inside_and_nowhere_else() {
    let _limit = time_limit("writes_inside_and_nowhere_else");
    let fixture = Fixture::new();
    let allowed = fixture.inside.join("allowed");
    let blocked = fixture.outside.join("blocked");

    assert_success(&fixture.script(&write_to(&allowed)));
    assert!(allowed.exists());

    assert!(!fixture.script(&write_to(&blocked)).status.success());
    assert!(!blocked.exists());

    let permitted = fixture
        .sandbox(&[&fixture.outside], &[], "allow")
        .args(["cmd.exe", "/c", &write_to(&blocked)])
        .output()
        .unwrap();
    assert_success(&permitted);

    // The grant left on `outside` must not help a sandbox that was not given that folder.
    std::fs::remove_file(&blocked).unwrap();
    assert!(!fixture.script(&write_to(&blocked)).status.success());
    assert!(!blocked.exists());
}

#[test]
fn changes_and_deletes_existing_files_only_inside() {
    let _limit = time_limit("changes_and_deletes_existing_files_only_inside");
    let fixture = Fixture::new();
    let own = fixture.inside.join("own");
    let other = fixture.outside.join("other");
    std::fs::write(&own, "old").unwrap();
    std::fs::write(&other, "old").unwrap();

    fixture.script(&format!("del /f /q \"{}\" \"{}\"", own.display(), other.display()));
    assert!(!own.exists());
    assert!(other.exists());

    fixture.script(&write_to(&other));
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "old");
}

#[test]
fn can_write_nowhere_without_writable_folders() {
    let _limit = time_limit("can_write_nowhere_without_writable_folders");
    let fixture = Fixture::new();
    let file = fixture.inside.join("file");
    let output = fixture
        .sandbox(&[], &[], "allow")
        .args(["cmd.exe", "/c", &format!("echo started& {}", write_to(&file))])
        .output()
        .unwrap();
    assert!(text(&output.stdout).contains("started"), "{}", text(&output.stderr));
    assert!(!file.exists());
}

#[test]
fn confines_child_processes() {
    let _limit = time_limit("confines_child_processes");
    let fixture = Fixture::new();
    let allowed = fixture.inside.join("allowed");
    let blocked = fixture.outside.join("blocked");
    fixture.script(&format!("cmd.exe /c echo x^> {}", allowed.display()));
    fixture.script(&format!("cmd.exe /c echo x^> {}", blocked.display()));
    assert!(allowed.exists());
    assert!(!blocked.exists());
}

#[test]
fn does_not_write_through_a_junction() {
    let _limit = time_limit("does_not_write_through_a_junction");
    let fixture = Fixture::new();
    let junction = fixture.inside.join("junction");
    let made = Command::new("cmd.exe")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&fixture.outside)
        .output()
        .unwrap();
    assert_success(&made);
    assert_success(&fixture.script("echo started"));
    fixture.script(&write_to(&junction.join("blocked")));
    assert!(!fixture.outside.join("blocked").exists());
}

/// Waits for a file that another process writes some time later.
fn appears(file: &Path) -> bool {
    for _ in 0..20 {
        if file.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

fn write_by_wmi(file: &Path) -> String {
    format!(
        "powershell -NoProfile -Command \"Invoke-CimMethod -ClassName Win32_Process \
         -MethodName Create -Arguments @{{CommandLine='cmd.exe /c echo x> {}'}}\"",
        file.display()
    )
}

/// A process started by a Windows service is not a child of the sandbox.
#[test]
fn cannot_have_wmi_write_for_it() {
    let _limit = time_limit("cannot_have_wmi_write_for_it");
    let fixture = Fixture::new();
    let control = fixture.outside.join("control");
    let blocked = fixture.outside.join("blocked");
    assert!(unsandboxed(&write_by_wmi(&control), &fixture.inside).status().unwrap().success());
    assert!(appears(&control), "the control never wrote");

    fixture.script(&write_by_wmi(&blocked));
    assert!(!appears(&blocked), "WMI started a process outside the sandbox");
}

/// Whether such a task also runs depends on how the account is signed in, so the control is
/// that it can be registered at all.
#[test]
fn cannot_have_the_task_scheduler_write_for_it() {
    let _limit = time_limit("cannot_have_the_task_scheduler_write_for_it");
    let fixture = Fixture::new();
    let name = format!("yukioshi-sandbox-test-{}", std::process::id());
    let write_by_task = |file: &Path| {
        format!(
            "schtasks /create /f /tn {name} /sc once /st 00:00 /tr \"cmd.exe /c echo x> {}\" \
             && schtasks /run /tn {name}",
            file.display()
        )
    };
    let schtasks = |action: &str| {
        Command::new("schtasks").args([action, "/tn", &name]).output().unwrap().status.success()
    };
    let delete = || Command::new("schtasks").args(["/delete", "/f", "/tn", &name]).output();
    let control = fixture.outside.join("control");
    let blocked = fixture.outside.join("blocked");
    unsandboxed(&write_by_task(&control), &fixture.inside).status().unwrap();
    let registered = schtasks("/query");
    appears(&control);
    delete().unwrap();
    assert!(registered, "the control could not register a task");

    fixture.script(&write_by_task(&blocked));
    let registered = schtasks("/query");
    let escaped = appears(&blocked);
    delete().unwrap();
    assert!(!registered && !escaped, "the command reached the task scheduler");
}

/// A file server, not this machine's token check, decides about writes to a share.
#[test]
fn does_not_write_through_a_network_share() {
    let _limit = time_limit("does_not_write_through_a_network_share");
    let fixture = Fixture::new();
    // The administrative share of the drive is closed to other accounts, so CI names a share
    // of the user profile instead.
    let share = std::env::var("YUKIOSHI_TEST_SHARE").ok();
    let through_share = |file: &Path| {
        if let Some(share) = &share {
            let profile = std::env::var_os("USERPROFILE").expect("USERPROFILE");
            let rest = file.strip_prefix(profile).expect("a file in the user profile");
            return PathBuf::from(format!("\\\\localhost\\{share}")).join(rest);
        }
        let path = file.to_str().unwrap();
        let (drive, rest) = path.split_once(":\\").expect("a path with a drive letter");
        PathBuf::from(format!("\\\\localhost\\{drive}$\\{rest}"))
    };
    let control = fixture.outside.join("control");
    let blocked = fixture.outside.join("blocked");
    let written = unsandboxed(&write_to(&through_share(&control)), &fixture.inside).status();
    assert!(written.unwrap().success() && control.exists(), "the control never wrote");

    assert_success(&fixture.script("echo started"));
    fixture.script(&write_to(&through_share(&blocked)));
    assert!(!blocked.exists(), "the sandbox wrote outside through a network share");
}

#[test]
fn keeps_normal_tools_working() {
    let _limit = time_limit("keeps_normal_tools_working");
    let fixture = Fixture::new();
    assert_success(&fixture.script("echo x> NUL && dir C:\\Windows > listing"));
    assert_success(&fixture.script("echo piped| findstr piped > from-pipe"));
    let powershell = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .args([
            "powershell.exe",
            "-NoProfile",
            "-Command",
            "'a b' | Set-Content ps; Get-Content ps",
        ])
        .output()
        .unwrap();
    assert_success(&powershell);
    assert!(text(&powershell.stdout).contains("a b"));
}

fn git_program(name: &str) -> PathBuf {
    let program_files = std::env::var_os("ProgramFiles").expect("ProgramFiles");
    Path::new(&program_files).join("Git").join(name)
}

#[test]
fn commits_with_git_and_its_hook() {
    let _limit = time_limit("commits_with_git_and_its_hook");
    let fixture = Fixture::new();
    assert_success(&fixture.script("git init -q . && echo content> file && git add file"));
    let hook = fixture.inside.join(".git\\hooks\\pre-commit");
    std::fs::write(hook, "#!/bin/sh\necho piped | grep piped > hooked\n").unwrap();
    let commit = fixture.script(
        "git -c user.name=test -c user.email=test@example.invalid commit -q -m message \
         && git log --oneline",
    );
    assert_success(&commit);
    assert!(text(&commit.stdout).contains("message"));
    assert!(fixture.inside.join("hooked").exists(), "{}", text(&commit.stderr));
}

/// Starts a shell from Git for Windows outside the sandbox and waits until it runs. Closing its
/// standard input ends it.
fn outside_msys_shell(fixture: &Fixture) -> Child {
    let outside = Command::new(git_program("usr\\bin\\sh.exe"))
        .args(["-c", "echo > ready; read line"])
        .current_dir(&fixture.outside)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(appears(&fixture.outside.join("ready")), "the outside shell never started");
    outside
}

/// The cause, shown by the test: an MSYS program outside creates a directory object in the
/// session's object namespace at medium integrity, and the sandbox cannot write to it.
#[test]
fn cannot_start_an_msys_shell_while_one_runs_outside() {
    let _limit = time_limit("cannot_start_an_msys_shell_while_one_runs_outside");
    let fixture = Fixture::new();
    let mut outside = outside_msys_shell(&fixture);
    let inside = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .arg(git_program("bin\\sh.exe"))
        .args(["-c", "echo started"])
        .output()
        .unwrap();
    outside.kill().unwrap();
    outside.wait().unwrap();
    assert!(!inside.status.success(), "{}", text(&inside.stdout));
    assert!(text(&inside.stderr).contains("NtCreateDirectoryObject(\\BaseNamedObjects\\msys-"));
}

#[test]
fn warns_when_a_command_fails_while_an_msys_program_runs_outside() {
    let _limit = time_limit("warns_when_a_command_fails_while_an_msys_program_runs_outside");
    let fixture = Fixture::new();
    let mut outside = outside_msys_shell(&fixture);
    let inside = fixture.script("exit 3");
    outside.kill().unwrap();
    outside.wait().unwrap();
    assert_eq!(inside.status.code(), Some(3), "{}", text(&inside.stderr));
    let warning = text(&inside.stderr);
    assert!(warning.contains("MSYS") && warning.contains("PowerShell"), "{warning}");
}

#[test]
fn a_successful_command_prints_nothing_of_the_launcher() {
    let _limit = time_limit("a_successful_command_prints_nothing_of_the_launcher");
    let fixture = Fixture::new();
    let mut outside = outside_msys_shell(&fixture);
    let inside = fixture.script("echo ok");
    outside.kill().unwrap();
    outside.wait().unwrap();
    assert_success(&inside);
    assert!(text(&inside.stdout).contains("ok"));
    assert_eq!(text(&inside.stderr), "");
}

#[test]
fn powershell_works_while_an_msys_program_runs_outside() {
    let _limit = time_limit("powershell_works_while_an_msys_program_runs_outside");
    let fixture = Fixture::new();
    let mut outside = outside_msys_shell(&fixture);
    let powershell = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .args(["powershell.exe", "-NoProfile", "-Command", "'ps ok'"])
        .output()
        .unwrap();
    outside.kill().unwrap();
    outside.wait().unwrap();
    assert_success(&powershell);
    assert!(text(&powershell.stdout).contains("ps ok"));
}

#[test]
fn msys_shell_works_again_after_the_outside_one_ends() {
    let _limit = time_limit("msys_shell_works_again_after_the_outside_one_ends");
    let fixture = Fixture::new();
    let mut outside = outside_msys_shell(&fixture);
    outside.kill().unwrap();
    outside.wait().unwrap();
    let inside = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .arg(git_program("bin\\sh.exe"))
        .args(["-c", "echo ok"])
        .output()
        .unwrap();
    assert_success(&inside);
    assert!(text(&inside.stdout).contains("ok"));
}

#[test]
fn runs_node_and_npm() {
    let _limit = time_limit("runs_node_and_npm");
    let fixture = Fixture::new();
    // Node talks to its child processes through named pipes.
    let node = "node -e \"const {execSync} = require('child_process'); \
                require('fs').writeFileSync('node', execSync('cmd /c echo child'))\"";
    assert_success(&fixture.script(node));
    assert!(std::fs::read_to_string(fixture.inside.join("node")).unwrap().contains("child"));

    let package =
        r#"{"name":"t","version":"1.0.0","scripts":{"t":"node -e 0 && echo ran> npm-ran"}}"#;
    std::fs::write(fixture.inside.join("package.json"), package).unwrap();
    let output = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .env("npm_config_cache", fixture.inside.join("npm-cache"))
        .args(["cmd.exe", "/c", "npm install --offline --no-audit --no-fund && npm run t"])
        .output()
        .unwrap();
    assert_success(&output);
    assert!(fixture.inside.join("npm-ran").exists());
}

#[test]
fn reaches_the_network_when_allowed() {
    let _limit = time_limit("reaches_the_network_when_allowed");
    let fixture = Fixture::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect =
        format!("(New-Object Net.Sockets.TcpClient).Connect('127.0.0.1', {port}); 'connected'");
    let output = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .args(["powershell.exe", "-NoProfile", "-Command", &connect])
        .output()
        .unwrap();
    assert!(text(&output.stdout).contains("connected"), "{}", text(&output.stderr));
}

#[test]
fn passes_through_input_output_and_exit_code() {
    let _limit = time_limit("passes_through_input_output_and_exit_code");
    let fixture = Fixture::new();
    let mut child = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .args(["cmd.exe", "/c", "findstr \"^\" & echo problem>&2 & exit 7"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"from the caller\r\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(text(&output.stdout).contains("from the caller"));
    assert!(text(&output.stderr).contains("problem"));
}

#[test]
fn loses_no_output() {
    let _limit = time_limit("loses_no_output");
    let fixture = Fixture::new();
    let size = 8 * 1024 * 1024;
    let output = fixture
        .sandbox(&[&fixture.inside], &[], "allow")
        .args(["powershell.exe", "-NoProfile", "-Command"])
        .arg(format!("[Console]::Out.Write('x' * {size})"))
        .output()
        .unwrap();
    assert_success(&output);
    assert_eq!(output.stdout.len(), size);
}

#[test]
fn ends_background_processes_with_the_command() {
    let _limit = time_limit("ends_background_processes_with_the_command");
    let fixture = Fixture::new();
    let late = fixture.inside.join("late");
    let script = "start /b cmd.exe /c \"ping -n 6 127.0.0.1 >NUL & echo x> late\"";

    let control = unsandboxed(&script.replace("late", "control"), &fixture.inside)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(control.success());
    assert_success(&fixture.script(script));
    std::thread::sleep(Duration::from_secs(10));
    assert!(fixture.inside.join("control").exists(), "the control never wrote");
    assert!(!late.exists());
}

#[test]
fn does_not_run_what_it_cannot_enforce() {
    let _limit = time_limit("does_not_run_what_it_cannot_enforce");
    let fixture = Fixture::new();
    let marker = fixture.inside.join("marker");
    let refused: [(&[&Path], &str); 2] = [(&[&fixture.outside], "allow"), (&[], "deny")];
    for (hidden, network) in refused {
        let output = fixture
            .sandbox(&[&fixture.inside], hidden, network)
            .args(["cmd.exe", "/c", &write_to(&marker)])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(125));
        assert!(text(&output.stderr).contains("cannot be enforced"));
        assert!(!marker.exists());
    }
}
