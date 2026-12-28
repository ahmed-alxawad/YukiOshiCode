//! The job endpoint on Windows: a named pipe that only this user can open.

use std::path::Path;

use tokio::net::windows::named_pipe::NamedPipeClient;

pub type Stream = NamedPipeClient;

/// ERROR_PIPE_BUSY.
const PIPE_BUSY: i32 = 231;
const BUSY_TRIES: u32 = 250;
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

pub async fn connect(path: &Path) -> std::io::Result<Stream> {
    use std::os::windows::io::IntoRawHandle;

    let name = yukioshi_agent_transport::pipe_name(path)?;
    // Every instance of the pipe may be taken for a moment, until the server has made the next one.
    let mut tries = 0;
    let handle = loop {
        match yukioshi_agent_transport::windows_security::open_job_pipe(&name) {
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) && tries < BUSY_TRIES => {
                tries += 1;
                tokio::time::sleep(BUSY_WAIT).await;
            }
            opened => break opened?,
        }
    };
    // SAFETY: the handle is an open pipe client made for overlapped use, and its ownership moves.
    unsafe { NamedPipeClient::from_raw_handle(handle.into_raw_handle()) }
}
