//! What the sandbox blocks and what still works, on real Windows.
//!
//! Every "blocked" case has a control that does the same thing with permission, so that a
//! command which fails for another reason cannot pass for a block.
#![cfg(windows)]

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;

/// `inside` may be granted to the sandbox, `outside` never is. Both are below the user profile,
/// where the signed-in user may write without the sandbox.
struct Fixture {
    _root: TempDir,
    inside: PathBuf,
    outside: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let profile = std::env::var_os("USERPROFILE").expect("USERPROFILE");
        let root = tempfile::tempdir_in(profile).expect("temporary folder");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        std::fs::create_dir(&inside).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let settings = root.path().join("settings.json");
        Self { _root: root, inside, outside, settings }
    }

    fn sandbox(&self, writable: &[&Path], hidden: &[&Path], network: &str) -> Command {
        let settings =
            serde_json::json!({ "writable": writable, "hidden": hidden, "network": network });
        std::fs::write(&self.settings, settings.to_string()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_yukioshi-sandbox-windows"));
        command.arg("--settings").arg(&self.settings).arg("--").current_dir(&self.inside);
        // The caller's temporary folder is not writable inside the sandbox.
        command.env("TEMP", &self.inside).env("TMP", &self.inside);
        command
    }

    /// Runs a cmd.exe script that may write in `inside`.
    fn script(&self, script: &str) -> Output {
        self.sandbox(&[&self.inside], &[], "allow")
            .args(["cmd.exe", "/c", script])
            .output()
            .unwrap()
    }
}

/// The same script without the sandbox. `raw_arg`, because cmd.exe does not understand the
/// quote escaping Rust would add.
fn unsandboxed(script: &str, folder: &Path) -> Command {
    let mut command = Command::new("cmd.exe");
    command.raw_arg(format!("/s /c \"{script}\"")).current_dir(folder);
    command
}

fn write_to(file: &Path) -> String {
    format!("echo x> \"{}\"", file.display())
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[track_caller]
fn assert_success(output: &Output) {
    assert!(output.status.success(), "{}: {}", output.status, text(&output.stderr));
}

#[test]
fn writes_inside_and_nowhere_else() {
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
    let fixture = Fixture::new();
    let control = fixture.outside.join("control");
    let blocked = fixture.outside.join("blocked");
    assert!(unsandboxed(&write_by_wmi(&control), &fixture.inside).status().unwrap().success());
    assert!(appears(&control), "the control never wrote");

    fixture.script(&write_by_wmi(&blocked));
    assert!(!appears(&blocked), "WMI started a process outside the sandbox");
}

#[test]
fn cannot_have_the_task_scheduler_write_for_it() {
    let fixture = Fixture::new();
    let name = format!("yukioshi-sandbox-test-{}", std::process::id());
    let write_by_task = |file: &Path| {
        format!(
            "schtasks /create /f /tn {name} /sc once /st 00:00 /tr \"cmd.exe /c echo x> {}\" \
             && schtasks /run /tn {name}",
            file.display()
        )
    };
    let delete = || Command::new("schtasks").args(["/delete", "/f", "/tn", &name]).output();
    let control = fixture.outside.join("control");
    let blocked = fixture.outside.join("blocked");
    assert!(unsandboxed(&write_by_task(&control), &fixture.inside).status().unwrap().success());
    let control_wrote = appears(&control);
    delete().unwrap();
    assert!(control_wrote, "the control never wrote");

    fixture.script(&write_by_task(&blocked));
    let escaped = appears(&blocked);
    delete().unwrap();
    assert!(!escaped, "the task scheduler started a process outside the sandbox");
}

/// A file server, not this machine's token check, decides about writes to a share.
#[test]
fn does_not_write_through_a_network_share() {
    let fixture = Fixture::new();
    let through_share = |file: &Path| {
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

#[test]
fn reaches_the_network_when_allowed() {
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
