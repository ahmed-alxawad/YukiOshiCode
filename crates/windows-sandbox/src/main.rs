//! yukioshi-sandbox-windows --settings <file.json> -- <program> [arguments...]
//!
//! Runs one command that can write only in the folders the settings name. Exit code: the
//! command's own, or 125 when it was not run.
//!
//! yukioshi-sandbox-windows --settings <file.json> --hold
//!
//! Labels the writable folders, prints "held", and keeps them labelled until standard input
//! closes. Then removes what no other command or hold uses. Exit code 0, or 125.
//!
//! yukioshi-sandbox-windows --release
//!
//! Removes what earlier commands left on their writable folders. Exit code 0, or 125.
//!
//! yukioshi-sandbox-windows --plan <plan.json> -- <program> [arguments...]
//! yukioshi-sandbox-windows --sweep <state folder>
//!
//! The AppContainer launcher of the agent sandbox (crates/sandbox), for commands.

use std::path::Path;
use std::process::ExitCode;

mod command_line;
#[cfg(any(windows, test))]
mod msys_check;
mod settings;
#[cfg(windows)]
mod windows;

const NOT_RUN: u8 = 125;
const USAGE: &str = "usage: yukioshi-sandbox-windows --settings <file.json> -- <program> \
                     [arguments...]\n       yukioshi-sandbox-windows --settings <file.json> --hold\n       \
                     yukioshi-sandbox-windows --release";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    if args.first().is_some_and(|flag| flag == "--plan" || flag == "--sweep") {
        std::process::exit(yukioshi_agent_sandbox::run_launcher(&args));
    }
    match run(&args) {
        // `process::exit` keeps all 32 bits of a Windows exit code, `ExitCode` only eight.
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("yukioshi-sandbox-windows: not run: {error:#}");
            ExitCode::from(NOT_RUN)
        }
    }
}

fn run(args: &[std::ffi::OsString]) -> anyhow::Result<i32> {
    if args.len() == 1 && args[0] == "--release" {
        return release();
    }
    if let [flag, settings_file, mode] = args
        && flag == "--settings"
        && mode == "--hold"
    {
        return hold(&settings::load(Path::new(settings_file))?);
    }
    let [flag, settings_file, separator, command @ ..] = args else {
        anyhow::bail!(USAGE);
    };
    anyhow::ensure!(flag == "--settings" && separator == "--" && !command.is_empty(), USAGE);
    let command: Vec<String> = command
        .iter()
        .map(|arg| {
            arg.clone()
                .into_string()
                .map_err(|bad| anyhow::anyhow!("argument is not valid Unicode: {}", bad.display()))
        })
        .collect::<anyhow::Result<_>>()?;
    let settings = settings::load(Path::new(settings_file))?;
    launch(&settings, &command)
}

#[cfg(windows)]
fn launch(settings: &settings::Settings, command: &[String]) -> anyhow::Result<i32> {
    windows::run(settings, command)
}

#[cfg(windows)]
fn release() -> anyhow::Result<i32> {
    windows::release().map(|()| 0)
}

#[cfg(windows)]
fn hold(settings: &settings::Settings) -> anyhow::Result<i32> {
    windows::hold(settings).map(|()| 0)
}

#[cfg(not(windows))]
fn hold(_settings: &settings::Settings) -> anyhow::Result<i32> {
    anyhow::bail!("this program sandboxes commands on Windows only")
}

#[cfg(not(windows))]
fn release() -> anyhow::Result<i32> {
    anyhow::bail!("this program sandboxes commands on Windows only")
}

#[cfg(not(windows))]
fn launch(_settings: &settings::Settings, _command: &[String]) -> anyhow::Result<i32> {
    anyhow::bail!("this program sandboxes commands on Windows only")
}
