//! The no-administrator sandbox: a restricted token that may write only where a folder grants
//! its capability SID, a private desktop, and a job that ends every process it started.

use crate::settings::Settings;
use anyhow::Result;
use anyhow::ensure;
use std::path::Path;

mod acl;
mod desktop;
mod job;
mod process;
mod token;
mod volume;

/// Runs the command and returns its exit code. Nothing is started if any step of the setup
/// fails.
pub fn run(settings: &Settings, command: &[String]) -> Result<i32> {
    let command_line = crate::command_line::build(command)?;
    volume::ensure_all_drives_enforce_permissions()?;
    ensure_launcher_is_protected(&settings.writable)?;

    let mut sids = Vec::with_capacity(settings.writable.len());
    for folder in &settings.writable {
        volume::ensure_folder_enforces_permissions(folder)?;
        let sid = token::Sid::for_folder(folder)?;
        acl::grant_write(folder, &sid)?;
        sids.push(sid);
    }
    // A restricted token needs at least one SID. This one is never granted anywhere.
    if sids.is_empty() {
        sids.push(token::Sid::without_any_grant()?);
    }

    let token = token::restricted(&sids)?;
    let desktop = desktop::PrivateDesktop::create()?;
    process::run(&token, &desktop, &command_line)
}

/// A command that could replace this program would choose what runs next time.
fn ensure_launcher_is_protected(writable: &[std::path::PathBuf]) -> Result<()> {
    let launcher = std::env::current_exe()?.canonicalize()?;
    ensure!(
        !writable.iter().any(|folder| is_inside(&launcher, folder)),
        "a writable folder contains the sandbox program itself ({})",
        launcher.display()
    );
    Ok(())
}

/// Windows file names ignore case.
fn is_inside(path: &Path, folder: &Path) -> bool {
    let lower = |path: &Path| std::path::PathBuf::from(path.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(folder))
}
