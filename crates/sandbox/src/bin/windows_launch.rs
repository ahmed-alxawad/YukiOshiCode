//! yukioshi-sandbox-windows --plan <plan.json> -- <program> [arguments]
//!
//! Runs one program in its own AppContainer, with only the folders and the network of the plan.
//! Exit code: the program's own, or 125 when it was not run (the reason is printed on stderr).
//! Windows only; elsewhere it starts nothing.

use std::ffi::OsString;

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(yukioshi_agent_sandbox::run_launcher(&args));
}
