//! Holds one terminal: `yukioshi-terminal-holder terminal-holder <dir> <id>`.

use std::{env, path::Path, process::ExitCode};

use yukioshi_agent_terminal::{HOLDER_ARG, run_holder};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [command, dir, id] = args.as_slice() else {
        eprintln!("usage: yukioshi-terminal-holder {HOLDER_ARG} <dir> <id>");
        return ExitCode::from(2);
    };
    if command != HOLDER_ARG {
        eprintln!("usage: yukioshi-terminal-holder {HOLDER_ARG} <dir> <id>");
        return ExitCode::from(2);
    }
    match run_holder(Path::new(dir), id) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yukioshi-terminal-holder: {error}");
            ExitCode::FAILURE
        }
    }
}
