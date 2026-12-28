//! Shared by the test files.
#![allow(dead_code)] // Each test file uses its own part.

pub mod time_limit;
use std::io::BufRead;
use std::io::BufReader;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use tempfile::TempDir;

/// `inside` may be granted to the sandbox, `outside` never is. Both are below the user profile,
/// where the signed-in user may write without the sandbox.
pub struct Fixture {
    pub root: TempDir,
    pub inside: PathBuf,
    pub outside: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let profile = std::env::var_os("USERPROFILE").expect("USERPROFILE");
        let root = tempfile::tempdir_in(profile).expect("temporary folder");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        std::fs::create_dir(&inside).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let settings = root.path().join("settings.json");
        Self { root, inside, outside, settings }
    }

    pub fn sandbox(&self, writable: &[&Path], hidden: &[&Path], network: &str) -> Command {
        let settings =
            serde_json::json!({ "writable": writable, "hidden": hidden, "network": network });
        std::fs::write(&self.settings, settings.to_string()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_yukioshi-sandbox-windows"));
        command.arg("--settings").arg(&self.settings).arg("--").current_dir(&self.inside);
        // The caller's temporary folder is not writable inside the sandbox.
        command.env("TEMP", &self.inside).env("TMP", &self.inside);
        command
    }

    /// Starts a session's hold on `writable` and returns once the folders are labelled.
    /// Closing its standard input ends the session.
    pub fn hold(&self, writable: &[&Path]) -> Child {
        let settings =
            serde_json::json!({ "writable": writable, "hidden": [], "network": "allow" });
        let file = self.root.path().join("hold.json");
        std::fs::write(&file, settings.to_string()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_yukioshi-sandbox-windows"))
            .arg("--settings")
            .arg(&file)
            .arg("--hold")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "held\n");
        child
    }

    /// Runs a cmd.exe script that may write in `inside`.
    pub fn script(&self, script: &str) -> Output {
        self.sandbox(&[&self.inside], &[], "allow")
            .args(["cmd.exe", "/c", script])
            .output()
            .unwrap()
    }
}

/// The same script without the sandbox. `raw_arg`, because cmd.exe does not understand the
/// quote escaping Rust would add.
pub fn unsandboxed(script: &str, folder: &Path) -> Command {
    let mut command = Command::new("cmd.exe");
    command.raw_arg(format!("/s /c \"{script}\"")).current_dir(folder);
    command
}

pub fn write_to(file: &Path) -> String {
    format!("echo x> \"{}\"", file.display())
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[track_caller]
pub fn assert_success(output: &Output) {
    assert!(output.status.success(), "{}: {}", output.status, text(&output.stderr));
}

/// Removes the labels that commands left behind.
pub fn release() {
    let status =
        Command::new(env!("CARGO_BIN_EXE_yukioshi-sandbox-windows")).arg("--release").status();
    assert!(status.unwrap().success());
}
