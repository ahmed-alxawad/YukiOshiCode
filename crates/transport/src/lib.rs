//! Accepts clients and passes their calls to a `Handler`.
//!
//! The protocol is JSON-RPC 2.0, one object per line. The server listens on a Unix socket in a
//! folder only this user can open, on a Windows named pipe only this user can open, or on the
//! program's stdin and stdout. It opens no network port. The first call of a client must be
//! `hello`, carrying the protocol version.

mod connection;
pub mod integrity;
mod peer;
mod platform;
mod rpc;
#[cfg(windows)]
pub mod windows_security;
mod wire;

use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{sync::watch, task::JoinHandle};
use yukioshi_agent_protocol::{Handler, Membership};

/// The named pipe that stands for an endpoint path on Windows. The server and every client of it use
/// this one mapping: the path itself is not a pipe.
pub fn pipe_name(path: &std::path::Path) -> io::Result<String> {
    let name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "the endpoint needs a file name")
    })?;
    Ok(format!(r"\\.\pipe\{name}"))
}

#[cfg(test)]
mod pipe_tests {
    #[test]
    fn an_endpoint_path_names_the_pipe_of_its_file_name() {
        let path = std::path::Path::new("jobs/job-1/job-1.sock");
        assert_eq!(super::pipe_name(path).unwrap(), r"\\.\pipe\job-1.sock");
        assert!(super::pipe_name(std::path::Path::new("/")).is_err());
    }
}

/// Connects to a server's Unix socket after checking that it is this user's own.
#[cfg(unix)]
pub async fn connect_own_socket(path: &std::path::Path) -> io::Result<tokio::net::UnixStream> {
    platform::unix::connect(path).await
}

/// Where the server listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A Unix socket file, in a folder only this user can open. On Windows the named pipe
    /// `\\.\pipe\<file name>` is used instead.
    Path(PathBuf),
    /// The endpoint of one job. As `Path`, except that on Windows its pipe also lets in the job's own
    /// AppContainer (see `yukioshi_agent_protocol::job_container_name`), and no other.
    Job(PathBuf),
    /// The program's stdin and stdout, for the one client that started the program.
    Stdio,
}

/// Limits for each client. The defaults suit a local program; tests use smaller ones.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Calls one client may have open at once. Further calls are refused.
    pub calls_per_client: usize,
    /// Bytes of answers and events one client may have waiting to be written.
    pub outbox_bytes: u32,
    /// How long one write may take before the client counts as stuck.
    pub write_stall: Duration,
    /// How long a client may take to say hello.
    pub hello_timeout: Duration,
    /// How long open calls get to finish when the server stops. Then the answers get up to half a
    /// second more to reach the clients.
    pub stop_grace: Duration,
    /// Connections the server keeps at once, for all clients of this user. A client over the limit
    /// is told so and closed.
    pub connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            calls_per_client: 32,
            outbox_bytes: 64 << 20,
            write_stall: Duration::from_secs(30),
            hello_timeout: Duration::from_secs(5),
            stop_grace: Duration::from_millis(1500),
            connections: 100,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("another backend already serves {}", .0.display())]
    AlreadyRunning(PathBuf),
    #[error("{} exists and is not a socket; remove it by hand", .0.display())]
    NotASocket(PathBuf),
    #[error("{} must be a folder that only this user owns, and not a link", .0.display())]
    NotPrivate(PathBuf),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// A running server. Dropping it without `stop` also ends the server.
pub struct Server {
    stop: watch::Sender<bool>,
    clients: Arc<AtomicUsize>,
    served: Arc<AtomicUsize>,
    task: JoinHandle<Result<(), TransportError>>,
}

impl Server {
    /// Clients that said hello and are still connected.
    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::SeqCst)
    }

    /// Clients that said hello since the server started, including those that have left. A client
    /// that comes and goes between two looks is still counted.
    pub fn served(&self) -> usize {
        self.served.load(Ordering::SeqCst)
    }

    /// Stops accepting clients, gives open calls a short grace period, answers the rest with an
    /// error, removes the socket file and returns when all of that is done.
    pub async fn stop(self) -> Result<(), TransportError> {
        // If the server already ended, nobody is listening, and the join below reports why.
        let _ = self.stop.send(true);
        self.task.await.map_err(|error| TransportError::Io(io::Error::other(error)))?
    }
}

/// Serves with the default limits. Callers are judged by their marks only.
pub async fn serve(
    endpoint: Endpoint,
    handler: Arc<dyn Handler>,
) -> Result<Server, TransportError> {
    serve_with(endpoint, handler, Limits::default()).await
}

/// Serves with the given limits. The endpoint is bound before this returns, so a second server on
/// the same socket fails here.
pub async fn serve_with(
    endpoint: Endpoint,
    handler: Arc<dyn Handler>,
    limits: Limits,
) -> Result<Server, TransportError> {
    start(endpoint, handler, limits, None).await
}

/// Serves with the default limits, and asks `members` whether a caller is one of the supervisor's
/// children. Without that answer, a caller on Windows cannot be judged, so it is refused.
pub async fn serve_checked(
    endpoint: Endpoint,
    handler: Arc<dyn Handler>,
    members: Arc<dyn Membership>,
) -> Result<Server, TransportError> {
    start(endpoint, handler, Limits::default(), Some(members)).await
}

async fn start(
    endpoint: Endpoint,
    handler: Arc<dyn Handler>,
    limits: Limits,
    members: Option<Arc<dyn Membership>>,
) -> Result<Server, TransportError> {
    let clients = Arc::new(AtomicUsize::new(0));
    let served = Arc::new(AtomicUsize::new(0));
    let ctx = Arc::new(connection::Context {
        handler,
        limits,
        clients: clients.clone(),
        served: served.clone(),
        members,
    });
    let (stop, stop_rx) = watch::channel(false);
    let task = match endpoint {
        Endpoint::Path(path) => platform_serve(&path, None, ctx, stop_rx).await?,
        Endpoint::Job(path) => {
            let container = yukioshi_agent_protocol::job_container_name(&path);
            platform_serve(&path, container, ctx, stop_rx).await?
        }
        Endpoint::Stdio => tokio::spawn(serve_stdio(ctx, stop_rx)),
    };
    Ok(Server { stop, clients, served, task })
}

#[cfg(unix)]
async fn platform_serve(
    path: &std::path::Path,
    container: Option<String>,
    ctx: Arc<connection::Context>,
    stop: watch::Receiver<bool>,
) -> Result<JoinHandle<Result<(), TransportError>>, TransportError> {
    platform::unix::serve(path, container, ctx, stop).await
}

#[cfg(windows)]
async fn platform_serve(
    path: &std::path::Path,
    container: Option<String>,
    ctx: Arc<connection::Context>,
    stop: watch::Receiver<bool>,
) -> Result<JoinHandle<Result<(), TransportError>>, TransportError> {
    platform::windows::serve(path, container, ctx, stop).await
}

async fn serve_stdio(
    ctx: Arc<connection::Context>,
    stop: watch::Receiver<bool>,
) -> Result<(), TransportError> {
    let peer = peer::launcher(ctx.members.as_deref());
    connection::run(tokio::io::stdin(), tokio::io::stdout(), peer, ctx, stop).await;
    Ok(())
}
