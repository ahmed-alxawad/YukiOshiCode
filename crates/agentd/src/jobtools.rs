//! `yukioshi-agentd job-tools`: the MCP server of one job, started by the agent of that job. Its
//! endpoint and secret come from the environment the backend gave the agent.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use yukioshi_agent_jobtools::handover::{ENDPOINT_ENV, SECRET_ENV, SUBCOMMAND};
use yukioshi_agent_jobtools::secret::Secret;

pub fn command(args: &[OsString]) -> Option<ExitCode> {
    let [command] = args else { return None };
    if command != SUBCOMMAND {
        return None;
    }
    let Some(endpoint) = std::env::var_os(ENDPOINT_ENV) else {
        eprintln!(
            "yukioshi-agentd: job-tools needs {ENDPOINT_ENV}; it is started by the job, not by hand"
        );
        return Some(ExitCode::from(2));
    };
    let Ok(secret) = std::env::var(SECRET_ENV) else {
        eprintln!(
            "yukioshi-agentd: job-tools needs {SECRET_ENV}; it is started by the job, not by hand"
        );
        return Some(ExitCode::from(2));
    };
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yukioshi-agentd: cannot start job-tools: {error}");
            return Some(ExitCode::FAILURE);
        }
    };
    let result = runtime
        .block_on(yukioshi_agent_jobtools::stdio::run(Path::new(&endpoint), Secret::new(secret)));
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yukioshi-agentd: job-tools stopped: {error}");
            ExitCode::FAILURE
        }
    })
}
