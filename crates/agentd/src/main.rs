//! `yukioshi-agentd`: the agent backend of YukiOshi Code.

mod idle;
mod log;
mod mask;
mod options;
mod run;
mod signals;

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let command = match options::parse(std::env::args_os().skip(1)) {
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
    match run::run(options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            tracing::error!("{message}");
            eprintln!("yukioshi-agentd: {message}");
            ExitCode::FAILURE
        }
    }
}
