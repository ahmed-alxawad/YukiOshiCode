//! The no-administrator sandbox: a low integrity token that may change only the writable
//! folders, a private desktop, and a job that ends every process it started.

use crate::msys_check::Outcome;
use crate::settings::Settings;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use std::fs::File;
use std::io::Write;
use std::path::Path;

mod desktop;
mod job;
mod label;
mod msys;
mod process;
mod token;
mod volume;

/// Runs the command and returns its exit code. Nothing is started if any step of the setup
/// fails.
pub fn run(settings: &Settings, command: &[String]) -> Result<i32> {
    let command_line = crate::command_line::build(command)?;
    // Held until the command has ended.
    let _labels = label_writable(settings)?;
    let token = token::low_integrity()?;
    // Looked at before the start, said only if the command fails: a successful one prints nothing
    // of the launcher's own.
    let warning = msys_warning(&token);
    let desktop = desktop::PrivateDesktop::create()?;
    let code = process::run(&token, &desktop, &command_line)?;
    if let Some(warning) = warning.filter(|_| code != 0) {
        eprintln!("{warning}");
    }
    Ok(code)
}

/// What the MSYS check has to say, if anything. A check that cannot finish does not stop the command.
fn msys_warning(token: &std::os::windows::io::OwnedHandle) -> Option<String> {
    // The check must see what the command sees: run as the low-integrity token, not this process.
    match msys::check_as(token) {
        Ok(Outcome::RunsOutside) => Some(MSYS_WARNING.to_owned()),
        Ok(Outcome::Clear) => None,
        Err(error) => Some(format!(
            "warning: could not check for MSYS programs outside the sandbox ({error:#}); \
             MSYS programs such as Git Bash may fail inside it."
        )),
    }
}

/// Said after a command failed that ran while an MSYS program runs outside the sandbox.
const MSYS_WARNING: &str = "warning: an MSYS program (Git Bash, or the shell git runs hooks with) \
runs outside the sandbox. MSYS programs cannot start inside it until it ends: close it, \
or use PowerShell as the shell.";

/// Keeps the writable folders labelled, between commands too, until standard input closes, which
/// it also does when the caller is killed. Then the labels that nobody else holds are removed.
pub fn hold(settings: &Settings) -> Result<()> {
    let labels = label_writable(settings)?;
    let mut out = std::io::stdout();
    writeln!(out, "held").and_then(|()| out.flush()).context("cannot tell the caller")?;
    // Whatever arrives is ignored, and a broken pipe ends the hold like a closed one.
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
    drop(labels);
    release()
}

/// The labels stay at least as long as the returned notes are held.
fn label_writable(settings: &Settings) -> Result<Vec<File>> {
    let state = label::state_folder()?;
    ensure_is_protected(&settings.writable, &std::env::current_exe()?.canonicalize()?)?;
    ensure_is_protected(&settings.writable, &state)?;

    for folder in &settings.writable {
        volume::ensure_folder_enforces_permissions(folder)?;
    }
    label::hold(&state, &settings.writable)
}

/// Removes the labels that earlier commands left on their writable folders.
pub fn release() -> Result<()> {
    label::release(&label::state_folder()?)
}

/// A command that could change this program or its notes would choose what a later run does.
fn ensure_is_protected(writable: &[std::path::PathBuf], own: &Path) -> Result<()> {
    ensure!(
        !writable.iter().any(|folder| is_inside(own, folder)),
        "a writable folder contains what the sandbox itself relies on ({})",
        own.display()
    );
    Ok(())
}

/// Windows file names ignore case.
fn is_inside(path: &Path, folder: &Path) -> bool {
    let lower = |path: &Path| std::path::PathBuf::from(path.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(folder))
}
