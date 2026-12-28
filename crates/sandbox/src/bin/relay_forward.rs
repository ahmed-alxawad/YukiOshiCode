//! The forwarder and the job helper as their own program, so that the sandbox's tests can run them. The backend runs the
//! same code through its own binary.

#[cfg(unix)]
fn main() {
    use std::ffi::OsString;

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some((flag, rest)) = args.split_first()
        && flag == yukioshi_agent_sandbox::JOB_HELPER_ARG
    {
        std::process::exit(yukioshi_agent_sandbox::run_job_helper(rest));
    }
    let rest = match args.split_first() {
        Some((flag, rest)) if flag == "--relay-forward" => rest,
        _ => &args[..],
    };
    std::process::exit(yukioshi_agent_sandbox::forward_relay(rest));
}

#[cfg(not(unix))]
fn main() {
    eprintln!("the relay forwarder runs on Unix systems only");
    std::process::exit(2);
}
