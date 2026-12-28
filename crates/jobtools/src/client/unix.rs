//! The job endpoint on Unix: a socket file in a folder only this user can open.

use std::path::Path;

use tokio::net::UnixStream;

pub type Stream = UnixStream;

pub async fn connect(path: &Path) -> std::io::Result<Stream> {
    yukioshi_agent_transport::connect_own_socket(path).await
}
