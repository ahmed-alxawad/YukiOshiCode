//! The listener: binds 127.0.0.1 only, accepts connections and runs the front on each one.

use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

use crate::config::{FIRST_PORT, ServerConfig};
use crate::error::ServerError;
use crate::front::Front;
use crate::status::{State, Status};

/// Time allowed to read a request's headers, a little above the Keep-Alive timeout as in the TypeScript server.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(65);

/// A running front. Dropping it does not stop it; call [`Running::shutdown`].
pub struct Running {
    addr: SocketAddr,
    status: Status,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Running {
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The URL clients use, `http://127.0.0.1:<port>`.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Stops accepting, closes open connections and waits for the listener to finish.
    pub async fn shutdown(mut self) {
        self.status.set(State::Stopping);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = self.task.await;
    }
}

/// Binds the listener, marks the service ready and starts serving.
pub async fn start(config: ServerConfig) -> Result<Running, ServerError> {
    let listener = bind(config.port).await?;
    let addr = listener.local_addr()?;
    let status = Status::new(State::Starting);
    let front = Arc::new(Front::new(config, status.clone(), addr.port()));
    status.set(State::Ready);
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(serve(listener, front, stopped));
    Ok(Running { addr, status, stop: Some(stop), task })
}

/// The given port, or the first free one from [`FIRST_PORT`]. Only the IPv4 loopback address is ever bound.
async fn bind(port: Option<u16>) -> Result<TcpListener, ServerError> {
    match port {
        Some(0) => Err(ServerError::InvalidPort),
        Some(port) => TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|source| ServerError::Bind { port, source }),
        None => first_free(FIRST_PORT).await,
    }
}

async fn first_free(from: u16) -> Result<TcpListener, ServerError> {
    for port in from..=u16::MAX {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(listener) => return Ok(listener),
            Err(source) if source.kind() == io::ErrorKind::AddrInUse => continue,
            Err(source) => return Err(ServerError::Bind { port, source }),
        }
    }
    Err(ServerError::NoFreePort)
}

async fn serve(listener: TcpListener, front: Arc<Front>, mut stopped: oneshot::Receiver<()>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                if let Ok((stream, _)) = accepted {
                    connections.spawn(connection(stream, front.clone()));
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            _ = &mut stopped => break,
        }
    }
    connections.abort_all();
}

async fn connection(stream: TcpStream, front: Arc<Front>) {
    let service = service_fn(move |request| {
        let front = front.clone();
        async move { Ok::<_, Infallible>(front.handle(request).await) }
    });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}
