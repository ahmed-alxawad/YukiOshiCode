//! `yukioshi-agentd`: the agent backend of YukiOshi Code.

mod idle;
mod installed;
mod log;
mod mask;
mod options;
mod run;
mod signals;
mod terminals;

use std::{ffi::OsString, path::Path, process::ExitCode};

/// The hidden way in: this program again, as the holder of one terminal.
fn hold_terminal(args: &[OsString]) -> Option<ExitCode> {
    let [command, dir, id] = args else { return None };
    if command != yukioshi_agent_terminal::HOLDER_ARG {
        return None;
    }
    let id = id.to_string_lossy();
    Some(match yukioshi_agent_terminal::run_holder(Path::new(dir), &id) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yukioshi-agentd: {error}");
            ExitCode::FAILURE
        }
    })
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = hold_terminal(&args) {
        return code;
    }
    let command = match options::parse(args.into_iter()) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let options = match command {
        // The release build compares this with the version it embedded, so nothing else.
        options::Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        options::Command::Run(options) => options,
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yukioshi-agentd: cannot start: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run::run(options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            tracing::error!("{message}");
            eprintln!("yukioshi-agentd: {message}");
            ExitCode::FAILURE
        }
    }
}
