//! Test helper only: the real container test needs a forwarder binary of its own. The shipped
//! forwarder is the backend binary with `--relay-forward` (the sandbox's `forward_relay`), the
//! same code as this one. It listens on the container's loopback and passes each connection to
//! the job's relay socket, then starts the program as its child.

#[cfg(unix)]
fn main() {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // The backend binary takes this flag first; the helper stands in for it.
    if args.first().is_some_and(|arg| arg == "--relay-forward") {
        args.remove(0);
    }
    std::process::exit(yukioshi_agent_sandbox::forward_relay(&args));
}

#[cfg(not(unix))]
fn main() {
    eprintln!("the relay forwarder runs on Unix systems only");
    std::process::exit(2);
}
