//! Unix sockets. The socket lives in a folder that only this user can open. A lock file next to the
//! socket says which backend owns it. A socket file left by a dead backend is replaced, a living
//! backend's socket never is.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use tokio::{
    net::{UnixListener, UnixStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::sleep,
};

use crate::{
    TransportError,
    connection::{self, Context, resume_panics, stopped},
    peer,
};

/// How long to wait after a failed accept, for example when out of file handles.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

pub(crate) fn effective_uid() -> u32 {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// Refuses a socket that is not this user's own, before anything is sent to it: the folder is a real
/// folder of this user that others cannot write, and the socket in it is this user's.
fn check_own_socket(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let refuse = |why: &str| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{}: {why}; nothing was sent to it", path.display()),
        )
    };
    let folder = path.parent().ok_or_else(|| refuse("the socket has no folder"))?;
    let meta = fs::symlink_metadata(folder)?;
    if !meta.is_dir() || meta.uid() != effective_uid() || meta.mode() & 0o022 != 0 {
        return Err(refuse("its folder is not a folder that only this user can change"));
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.uid() != effective_uid() {
        return Err(refuse("it is not a socket of this user"));
    }
    Ok(())
}

/// Connects to a server of this user: the socket and its folder are checked first, and then the
/// account of the process that answered.
pub(crate) async fn connect(path: &Path) -> io::Result<tokio::net::UnixStream> {
    check_own_socket(path)?;
    let stream = tokio::net::UnixStream::connect(path).await?;
    if stream.peer_cred()?.uid() != effective_uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the server on the socket runs as another user; nothing was sent to it",
        ));
    }
    Ok(stream)
}

/// Owns the socket file and its lock. Dropping it removes the socket, then releases the lock.
struct Claim {
    path: PathBuf,
    _lock: File,
}

impl Drop for Claim {
    fn drop(&mut self) {
        // A file that is already gone is the goal. Any other failure leaves a stale socket, and the
        // next start replaces it, so nothing is lost by ignoring the error here.
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) async fn serve(
    path: &Path,
    // Only Windows tells a job's pipe apart: the job sees its own socket file and no other.
    _container: Option<String>,
    ctx: Arc<Context>,
    stop: watch::Receiver<bool>,
) -> Result<JoinHandle<Result<(), TransportError>>, TransportError> {
    let (listener, claim) = bind(path)?;
    Ok(tokio::spawn(accept_loop(listener, claim, ctx, stop)))
}

fn bind(path: &Path) -> Result<(UnixListener, Claim), TransportError> {
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .ok_or_else(|| TransportError::NotPrivate(path.to_path_buf()))?;
    ensure_private_folder(folder)?;
    let lock = lock_socket(path)?;
    remove_stale_socket(path)?;
    // The address of a unix socket is short (104 bytes on macOS): say what to do about it.
    std::os::unix::net::SocketAddr::from_pathname(path).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("socket path {} is too long; use a shorter data folder", path.display()),
        )
    })?;
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok((listener, Claim { path: path.to_path_buf(), _lock: lock }))
}

/// Creates the folder as 0700, or checks that an existing one is this user's and tightens it.
fn ensure_private_folder(folder: &Path) -> Result<(), TransportError> {
    match fs::symlink_metadata(folder) {
        Ok(meta) => {
            if !meta.is_dir() || meta.uid() != effective_uid() {
                return Err(TransportError::NotPrivate(folder.to_path_buf()));
            }
            if meta.mode() & 0o077 != 0 {
                fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new().mode(0o700).create(folder)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

/// Takes the lock for this socket. It fails while another live backend holds it.
fn lock_socket(path: &Path) -> Result<File, TransportError> {
    let mut lock_name = path.as_os_str().to_owned();
    lock_name.push(".lock");
    // Owner-only from creation, and never through a link: a link planted in the socket folder must
    // not make this process open or lock another file.
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(lock_name)?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(TransportError::AlreadyRunning(path.to_path_buf())),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Removes a socket file that nobody holds. The lock is already ours, so no living backend can
/// own it. Any other kind of file is left alone.
fn remove_stale_socket(path: &Path) -> Result<(), TransportError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            fs::remove_file(path)?;
            Ok(())
        }
        Ok(_) => Err(TransportError::NotASocket(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn accept_loop(
    listener: UnixListener,
    claim: Claim,
    ctx: Arc<Context>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), TransportError> {
    let owner = effective_uid();
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => break,
            Some(joined) = connections.join_next(), if !connections.is_empty() => resume_panics(joined),
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => admit(stream, owner, &ctx, &stop, &mut connections),
                // A failed accept is often temporary, such as running out of file handles.
                Err(_) => sleep(ACCEPT_BACKOFF).await,
            },
        }
    }
    while let Some(joined) = connections.join_next().await {
        resume_panics(joined);
    }
    drop(claim);
    Ok(())
}

fn admit(
    stream: UnixStream,
    owner: u32,
    ctx: &Arc<Context>,
    stop: &watch::Receiver<bool>,
    connections: &mut JoinSet<()>,
) {
    // A caller whose user cannot be read is dropped without a reply.
    let Ok(credentials) = stream.peer_cred() else {
        return;
    };
    // Another user's program is refused without a reply.
    if credentials.uid() != owner {
        return;
    }
    if connections.len() >= ctx.limits.connections {
        // Best effort: a new connection has room for this one short line.
        let _ = stream.try_write(&connection::too_many_clients_line(ctx.limits.connections));
        return;
    }
    let pid = credentials.pid().and_then(|pid| u32::try_from(pid).ok());
    let (reader, writer) = stream.into_split();
    connections.spawn(connection::run(
        reader,
        writer,
        peer::caller(pid, ctx.members.as_deref()),
        ctx.clone(),
        stop.clone(),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_file_is_created_owner_only() {
        let dir = tempfile::tempdir().expect("a folder");
        let socket = dir.path().join("backend.sock");
        let _lock = lock_socket(&socket).expect("the lock is taken");
        let mode =
            fs::metadata(dir.path().join("backend.sock.lock")).expect("the lock file").mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_lock_file_that_is_a_link_is_refused_and_its_target_is_left_alone() {
        let dir = tempfile::tempdir().expect("a folder");
        let target = dir.path().join("elsewhere");
        fs::write(&target, "keep").expect("a file");
        let socket = dir.path().join("backend.sock");
        std::os::unix::fs::symlink(&target, dir.path().join("backend.sock.lock")).expect("a link");

        assert!(lock_socket(&socket).is_err(), "a lock through a link is refused");
        assert_eq!(fs::read_to_string(&target).expect("the target"), "keep");
    }
}
