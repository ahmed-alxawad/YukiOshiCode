//! Unix sockets. The socket lives in a folder that only this user can open. A lock file next to the
//! socket says which backend owns it. A socket file left by a dead backend is replaced, a living
//! backend's socket never is.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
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
    let lock = OpenOptions::new().create(true).write(true).truncate(false).open(lock_name)?;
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
