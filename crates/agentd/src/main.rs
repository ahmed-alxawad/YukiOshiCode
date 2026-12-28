//! `yukioshi-agentd`: the agent backend of YukiOshi Code.

mod idle;
mod installed;
mod jobtools;
mod log;
mod mask;
mod options;
mod run;
mod safety;
mod service;
mod signals;
mod terminals;
mod vm;
mod watchdog;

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

/// The hidden way in: this program again, as the forwarder of a job's relay inside its sandbox.
#[cfg(unix)]
fn relay_forwarder(args: &[OsString]) -> Option<ExitCode> {
    let [flag, rest @ ..] = args else { return None };
    if flag != "--relay-forward" {
        return None;
    }
    Some(ExitCode::from(yukioshi_agent_sandbox::forward_relay(rest) as u8))
}

/// The hidden way in: this program again, as the helper that starts a job with its own terminal inside
/// its sandbox. It sets the default Ctrl-C disposition and runs the job's program.
#[cfg(unix)]
fn job_helper(args: &[OsString]) -> Option<ExitCode> {
    let [flag, rest @ ..] = args else { return None };
    if flag != yukioshi_agent_sandbox::JOB_HELPER_ARG {
        return None;
    }
    Some(ExitCode::from(yukioshi_agent_sandbox::run_job_helper(rest) as u8))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = hold_terminal(&args) {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = relay_forwarder(&args) {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = yukioshi_agent_supervisor::run_watcher(&args) {
        return code;
    }
    #[cfg(unix)]
    if let Some(code) = job_helper(&args) {
        return code;
    }
    if let Some(code) = jobtools::command(&args) {
        return code;
    }
    if let Some(code) = service::command(&args) {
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
    // Started before anything else that can hang: a start that is not ready in time exits by itself.
    let ready = match watchdog::exit_if_slow(watchdog::start_limit()) {
        Ok(ready) => ready,
        Err(message) => {
            eprintln!("yukioshi-agentd: {message}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yukioshi-agentd: cannot start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let data_dir = options.data_dir.clone();
    let supervised = options.service;
    if supervised {
        service::supervise::started(&data_dir);
    }
    match runtime.block_on(run::run(options, ready)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) if supervised => service::supervise::after_failure(&data_dir, &message),
        Err(message) => {
            tracing::error!("{message}");
            eprintln!("yukioshi-agentd: {message}");
            ExitCode::FAILURE
        }
    }
}
