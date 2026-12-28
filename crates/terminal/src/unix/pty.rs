//! Pseudo-terminals for Unix.
//!
//! Adapted from herdr-core (Apache-2.0, github.com/herdrdev/herdr-core at b7a5ad18, file
//! crates/herdr-core/src/platform/unix.rs, functions `spawn_pty` and `resize`). Changed: the
//! caller passes the environment and size explicitly, errors are returned instead of ignored, and
//! the function for hanging up a process group is new.

use std::{
    fs::File,
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    process::{Child, Command, Stdio},
    time::Duration,
};

use crate::{Exit, Size, protocol::Spawn};

/// The holder's end of the pseudo-terminal.
pub type Master = File;
/// The program, as the holder waits for it.
pub type Process = Child;

/// The program and every process it started. On Unix they share a process group.
pub struct Group {
    pid: u32,
}

impl Group {
    /// Asks the group to end (SIGHUP).
    pub fn hang_up(&self) -> io::Result<()> {
        signal_group(self.pid, libc::SIGHUP)
    }

    /// Ends the group at once (SIGKILL).
    pub fn kill(&self) -> io::Result<()> {
        signal_group(self.pid, libc::SIGKILL)
    }
}

/// How long after the size is back the program is told once more.
const REDRAW_AGAIN: Duration = Duration::from_millis(250);

/// Makes the program redraw at the size it has. A program draws again only when the size differs, so
/// it is set one row less and back. A handler that is still running for the first change can miss
/// the second and keep the smaller size (bash's WINCH trap does this), so the program in the
/// foreground gets the signal once more a little later.
pub fn redraw(master: &Master, group: &Group, size: Size) -> io::Result<()> {
    let less = Size { rows: size.rows.saturating_sub(1).max(1), ..size };
    set_size(master, less)?;
    std::thread::sleep(Duration::from_millis(30));
    set_size(master, size)?;
    let master = master.try_clone()?;
    let program = group.pid;
    std::thread::spawn(move || {
        std::thread::sleep(REDRAW_AGAIN);
        // SAFETY: the descriptor is this thread's own copy; the call only reads.
        let front = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
        // A program that has ended has nothing to draw: the error is of no use.
        let _ = signal_group(
            u32::try_from(front).ok().filter(|pid| *pid > 0).unwrap_or(program),
            libc::SIGWINCH,
        );
    });
    Ok(())
}

fn winsize(size: Size) -> libc::winsize {
    libc::winsize { ws_row: size.rows, ws_col: size.cols, ws_xpixel: 0, ws_ypixel: 0 }
}

/// Starts the program on a new pseudo-terminal.
pub fn start(spawn: &Spawn) -> io::Result<(Master, Process, Group)> {
    let (master, slave) = open(spawn.size)?;
    set_nonblocking(&master)?;
    let child = spawn_program(spawn, slave)?;
    let group = Group { pid: child.id() };
    Ok((master, child, group))
}

/// Returns the master and the slave end. Both are closed on exec.
fn open(size: Size) -> io::Result<(File, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    let mut window = winsize(size);
    // macOS takes a mutable pointer here, Linux a constant one.
    let window = std::ptr::from_mut(&mut window);
    // SAFETY: the pointers are valid for the duration of the call; a null name and attributes are
    // allowed by openpty.
    let rc = unsafe {
        libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), window)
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
fn spawn_program(spawn: &Spawn, slave: OwnedFd) -> io::Result<Child> {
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

/// Starts a holder in a session of its own, so that closing the backend's terminal or ending its
/// process group does not end the holder.
pub fn spawn_holder(command: &mut Command) -> io::Result<Child> {
    // SAFETY: the closure only calls setsid, which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}

/// Points standard input and output at the null device, so that nothing it might write blocks
/// the client that started this holder.
pub fn detach_stdio() -> io::Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    for fd in [0, 1] {
        // SAFETY: both descriptors are valid; dup2 replaces the old standard stream.
        if unsafe { libc::dup2(null.as_raw_fd(), fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn set_size(master: &File, size: Size) -> io::Result<()> {
    let window = winsize(size);
    // SAFETY: the descriptor is open for as long as `master` lives, and `window` is valid.
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ as _, &window) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sends `signal` to the process group `pgid`. A group that has already ended is not an error.
fn signal_group(pgid: u32, signal: i32) -> io::Result<()> {
    // SAFETY: killpg only sends a signal.
    if unsafe { libc::killpg(pgid as libc::pid_t, signal) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    Ok(())
}

/// Makes reads and writes on `master` fail with `WouldBlock` instead of waiting. Callers wait with
/// `poll_readable` or `poll_writable` first, so no thread stays blocked in the kernel.
fn set_nonblocking(master: &File) -> io::Result<()> {
    // SAFETY: the descriptor is open for as long as `master` lives; fcntl only reads and sets flags.
    let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: as above.
    if unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Waits up to `timeout_ms` for `master` to become readable or to hang up. Returns whether it did.
pub fn poll_readable(master: &File, timeout_ms: i32) -> io::Result<bool> {
    poll_master(master, libc::POLLIN, timeout_ms)
}

/// Waits up to `timeout_ms` for `master` to take more input, or to hang up. Returns whether it did.
pub fn poll_writable(master: &File, timeout_ms: i32) -> io::Result<bool> {
    poll_master(master, libc::POLLOUT, timeout_ms)
}

/// How long one wait for the program to take input lasts before `stop` is asked again.
const WRITE_POLL_MS: i32 = 100;

/// Writes all of `bytes` to the program, waiting while it does not take them. Gives up with an
/// error once `stop` holds, so a program that never reads cannot hold the caller past the end.
pub fn write_input(master: &File, mut bytes: &[u8], stop: &dyn Fn() -> bool) -> io::Result<()> {
    while !bytes.is_empty() {
        if stop() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the holder is ending"));
        }
        if !poll_writable(master, WRITE_POLL_MS)? {
            continue;
        }
        match (&*master).write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            // The program took less than was offered, or the write was interrupted: wait again.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn poll_master(master: &File, events: libc::c_short, timeout_ms: i32) -> io::Result<bool> {
    let mut entry = libc::pollfd { fd: master.as_raw_fd(), events, revents: 0 };
    // SAFETY: one valid pollfd is passed.
    let rc = unsafe { libc::poll(&mut entry, 1, timeout_ms) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rc > 0)
}

/// Waits for the program to end and reads how it ended.
pub fn wait(child: &mut Child) -> io::Result<Exit> {
    let status = child.wait()?;
    Ok(Exit { code: status.code(), signal: status.signal() })
}
