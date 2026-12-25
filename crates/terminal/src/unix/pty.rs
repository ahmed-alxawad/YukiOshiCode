//! Pseudo-terminals for Unix.
//!
//! Adapted from herdr-core (Apache-2.0, github.com/herdrdev/herdr-core at b7a5ad18), file
//! crates/herdr-core/src/platform/unix.rs, functions `spawn_pty` and `resize`. Changed: the
//! caller passes the environment and size explicitly, errors are returned instead of ignored, and
//! the function for hanging up a process group is new.

use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

use crate::Size;
use crate::protocol::Spawn;

fn winsize(size: Size) -> libc::winsize {
    libc::winsize { ws_row: size.rows, ws_col: size.cols, ws_xpixel: 0, ws_ypixel: 0 }
}

/// Returns the master and the slave end. Both are closed on exec.
pub fn open(size: Size) -> io::Result<(File, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    let window = winsize(size);
    // SAFETY: the pointers are valid for the duration of the call; a null name and attributes are
    // allowed by openpty.
    let rc = unsafe {
        libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &window)
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty returned two new descriptors that nothing else owns.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
        // SAFETY: fd is open; FD_CLOEXEC only changes the descriptor flags.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((File::from(master), slave))
}

/// Starts the program as the leader of a new session, with the slave end as its terminal.
pub fn spawn(spawn: &Spawn, slave: OwnedFd) -> io::Result<Child> {
    let mut command = Command::new(&spawn.program);
    command
        .args(&spawn.args)
        .env_clear()
        .envs(&spawn.env)
        .current_dir(&spawn.cwd)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    // SAFETY: the closure only calls setsid and ioctl, which are async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}

pub fn set_size(master: &File, size: Size) -> io::Result<()> {
    let window = winsize(size);
    // SAFETY: the descriptor is open for as long as `master` lives, and `window` is valid.
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ as _, &window) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Makes the child start a session of its own, so that closing the backend's terminal or ending
/// its process group does not end the holder.
pub fn own_session(command: &mut Command) {
    // SAFETY: the closure only calls setsid, which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Sends `signal` to the process group `pgid`. A group that has already ended is not an error.
pub fn signal_group(pgid: u32, signal: i32) -> io::Result<()> {
    // SAFETY: killpg only sends a signal.
    if unsafe { libc::killpg(pgid as libc::pid_t, signal) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    Ok(())
}

/// Waits up to `timeout_ms` for `master` to become readable or to hang up. Returns whether it did.
pub fn poll_readable(master: &File, timeout_ms: i32) -> io::Result<bool> {
    let mut entry = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd is passed.
    let rc = unsafe { libc::poll(&mut entry, 1, timeout_ms) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rc > 0)
}
