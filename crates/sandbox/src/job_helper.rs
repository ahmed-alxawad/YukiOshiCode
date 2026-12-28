//! The job helper: the hidden mode of the backend's own binary that starts the program of a job with its
//! own terminal. Bubblewrap is started with SIGINT ignored, so that Ctrl-C from the job's terminal does
//! not kill it; the job must get the default disposition back, or it could not set its own trap. This
//! helper sets that default and then runs the program. It needs no `env` on the job's path, because
//! busybox and other minimal systems have an `env` that cannot set a signal's default.

use std::ffi::OsString;

/// The first argument that makes a program answer as the job helper. The rest is the program and its
/// arguments, which are run as they are.
pub const JOB_HELPER_ARG: &str = "--job-helper";

/// Sets SIGINT back to its default, then replaces this process with the program. Returns only when the
/// program cannot be run, with the code that the shell gives such a failure.
pub fn run_job_helper(args: &[OsString]) -> i32 {
    use std::os::unix::process::CommandExt;

    let Some((program, rest)) = args.split_first() else {
        eprintln!("the job helper has no program to run; nothing was run");
        return 125;
    };
    // SAFETY: restoring the default disposition of a signal touches no memory of this process.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
    }
    let error = std::process::Command::new(program).args(rest).exec();
    eprintln!("the job's program cannot be run: {error}");
    if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
}
