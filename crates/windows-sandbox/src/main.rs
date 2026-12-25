//! yukioshi-sandbox-windows --settings <file.json> -- <program> [arguments...]
//!
//! Runs one command that can write only in the folders the settings name. Exit code: the
//! command's own, or 125 when it was not run.

use std::path::Path;
use std::process::ExitCode;

mod command_line;
mod settings;
#[cfg(windows)]
mod windows;

const NOT_RUN: u8 = 125;
const USAGE: &str =
    "usage: yukioshi-sandbox-windows --settings <file.json> -- <program> [arguments...]";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match run(&args) {
        // `process::exit` keeps all 32 bits of a Windows exit code, `ExitCode` only eight.
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("yukioshi-sandbox-windows: command not run: {error:#}");
            ExitCode::from(NOT_RUN)
        }
    }
}

fn run(args: &[std::ffi::OsString]) -> anyhow::Result<i32> {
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

#[cfg(not(windows))]
fn launch(_settings: &settings::Settings, _command: &[String]) -> anyhow::Result<i32> {
    anyhow::bail!("this program sandboxes commands on Windows only")
}
