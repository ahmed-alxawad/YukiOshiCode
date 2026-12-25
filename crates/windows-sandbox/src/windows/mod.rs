//! The no-administrator sandbox: a low integrity token that may change only the writable
//! folders, a private desktop, and a job that ends every process it started.

use crate::settings::Settings;
use anyhow::Result;
use anyhow::ensure;
use std::path::Path;

mod desktop;
mod job;
mod label;
mod process;
mod token;
mod volume;

/// Runs the command and returns its exit code. Nothing is started if any step of the setup
/// fails.
pub fn run(settings: &Settings, command: &[String]) -> Result<i32> {
    let command_line = crate::command_line::build(command)?;
    let state = label::state_folder()?;
    ensure_is_protected(&settings.writable, &std::env::current_exe()?.canonicalize()?)?;
    ensure_is_protected(&settings.writable, &state)?;

    for folder in &settings.writable {
        volume::ensure_folder_enforces_permissions(folder)?;
    }
    // Held until the command has ended.
    let _labels = label::hold(&state, &settings.writable)?;
    let token = token::low_integrity()?;
    let desktop = desktop::PrivateDesktop::create()?;
    process::run(&token, &desktop, &command_line)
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
