//! Folders and sockets of the holders. Only the same user may reach a holder.

use std::{
    fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use crate::util::remove_if_exists;

/// What a holder listens on and a client connects to.
pub type Stream = UnixStream;

/// Longest socket path that works on every Unix (macOS limits it to 104 bytes).
const MAX_SOCKET_PATH: usize = 103;
const PRIVATE_DIR_MODE: u32 = 0o700;

/// Creates the folder when missing. An existing folder must belong to this user, must not be a
/// link, and is set to mode 0700 when it is looser.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dir).is_err() {
        fs::DirBuilder::new().recursive(true).mode(PRIVATE_DIR_MODE).create(dir)?;
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::other(format!("{} is not a folder", dir.display())));
    }
    if meta.uid() != effective_uid() {
        return Err(io::Error::other(format!("{} belongs to another user", dir.display())));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(PRIVATE_DIR_MODE))?;
    }
    Ok(())
}

pub fn check_socket_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().as_bytes().len() > MAX_SOCKET_PATH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("socket path {} is too long; use a shorter data folder", path.display()),
        ));
    }
    Ok(())
}

/// Refuses a holder's socket that is not this user's own, before anything is sent to it.
fn require_own_socket(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    // SAFETY: geteuid takes no arguments and cannot fail.
    let own = unsafe { libc::geteuid() };
    let folder = fs::symlink_metadata(path.parent().unwrap_or(path))?;
    let socket = fs::symlink_metadata(path)?;
    let folder_is_own = folder.is_dir() && folder.uid() == own && folder.mode() & 0o022 == 0;
    if !folder_is_own || !socket.file_type().is_socket() || socket.uid() != own {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not this user's own socket; nothing was sent to it", path.display()),
        ));
    }
    Ok(())
}

/// Connects, and gives up after `timeout` on each later read or write.
pub fn connect(path: &Path, timeout: Duration) -> io::Result<UnixStream> {
    require_own_socket(path)?;
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

/// The holder's end of a terminal: the socket is bound under a staging name, and published under
/// the terminal's name once its program runs. A listener that is dropped unpublished removes the
/// staging socket.
pub struct Listener {
    listener: UnixListener,
    staging: PathBuf,
    socket: PathBuf,
}

impl Listener {
    pub fn bind(staging: &Path, socket: &Path) -> io::Result<Self> {
        let listener = UnixListener::bind(staging)?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener, staging: staging.to_path_buf(), socket: socket.to_path_buf() })
    }

    pub fn publish(&self) -> io::Result<()> {
        fs::rename(&self.staging, &self.socket)
    }

    /// The next client, or `None` when none came within `wait`.
    pub fn accept(&self, wait: Duration) -> io::Result<Option<Stream>> {
        match self.listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                Ok(Some(stream))
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(wait);
                Ok(None)
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // A failure here leaves a staging file that the next start of this terminal removes.
        let _ = remove_if_exists(&self.staging);
    }
}

/// Two connected ends, for tests.
#[cfg(test)]
pub fn pair() -> io::Result<(Stream, Stream)> {
    UnixStream::pair()
}

/// Whether the other end of `stream` runs as this user.
pub fn peer_is_same_user(stream: &UnixStream) -> io::Result<bool> {
    Ok(peer_uid(stream)? == effective_uid())
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for the size passed to the kernel.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

#[cfg(not(target_os = "linux"))]
fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both pointers refer to valid locals.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

fn effective_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}
