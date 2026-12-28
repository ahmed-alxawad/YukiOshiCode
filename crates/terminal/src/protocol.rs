// Follows the design of herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0), and a few lines come from it.
// Changed for YukiOshi Code.

//! Frames and messages between a client and a holder.
//!
//! A frame is `[kind u8][length u32 LE][payload]`. Control frames carry JSON; output and input
//! carry raw bytes. The holder reads one spawn request from its standard input and writes one
//! reply to its standard output; after that, each client connection starts with one request.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::PathBuf,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Size, TerminalId, TerminalInfo};

pub const PROTOCOL_VERSION: u32 = 1;
/// The largest payload one frame may carry.
pub const MAX_FRAME: usize = 1 << 20;
/// Output goes out in pieces of at most this size.
pub const CHUNK: usize = 64 << 10;

pub const CONTROL: u8 = 0;
pub const OUTPUT: u8 = 1;
pub const INPUT: u8 = 2;
/// Eight bytes: how many output bytes this client lost because it read too slowly.
pub const LOST: u8 = 3;
/// JSON `Exit`, sent once to attached clients when the program has ended.
pub const EXITED: u8 = 4;

pub struct Frame {
    pub kind: u8,
    pub payload: Vec<u8>,
}

pub fn write_frame(out: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame larger than 1 MiB"));
    }
    let len = payload.len() as u32;
    let mut header = [0u8; 5];
    header[0] = kind;
    header[1..].copy_from_slice(&len.to_le_bytes());
    out.write_all(&header)?;
    out.write_all(payload)?;
    out.flush()
}

/// `Ok(None)` when the other side closed the connection between two frames.
pub fn read_frame(input: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut header = [0u8; 5];
    let mut filled = 0;
    while filled < header.len() {
        match input.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            // A header cut short is a broken connection, not the end of the frames.
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the connection ended inside a frame header",
                ));
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame larger than 1 MiB"));
    }
    let mut payload = vec![0; len];
    input.read_exact(&mut payload)?;
    Ok(Some(Frame { kind: header[0], payload }))
}

pub fn write_json(out: &mut impl Write, kind: u8, value: &impl Serialize) -> io::Result<()> {
    let payload = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_frame(out, kind, &payload)
}

pub fn parse_json<T: DeserializeOwned>(frame: &Frame) -> io::Result<T> {
    serde_json::from_slice(&frame.payload)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// A request from a client to a holder. `version` is checked before anything else.
#[derive(Debug, Serialize, Deserialize)]
pub struct Call {
    pub version: u32,
    pub request: Request,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Info,
    Resize { size: Size },
    Close,
    Attach { size: Size, control: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Done,
    Info { terminal: TerminalInfo },
    Attached { replay_len: u64, controls: bool },
    Failed { message: String },
    VersionMismatch { version: u32 },
}

/// The first and only message to a new holder, on its standard input.
#[derive(Debug, Serialize, Deserialize)]
pub struct Spawn {
    pub id: TerminalId,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// The whole environment of the program, sent here and never through argv or a file.
    pub env: BTreeMap<String, String>,
    pub size: Size,
    /// Whether the program keeps running while no backend is connected. Without it the holder ends
    /// once no backend has come for the idle limit (see `IDLE_LIMIT` in holder.rs).
    #[serde(default)]
    pub keep_running: bool,
}

#[cfg(test)]
mod tests {
    use super::{CONTROL, read_frame, write_frame};

    #[test]
    fn a_frame_round_trips_and_the_end_between_frames_is_none() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, CONTROL, b"hello").expect("write");
        let mut input = bytes.as_slice();
        let frame = read_frame(&mut input).expect("read").expect("one frame");
        assert_eq!(frame.payload, b"hello");
        assert!(read_frame(&mut input).expect("read").is_none());
    }

    #[test]
    fn a_connection_cut_inside_a_header_is_an_error_not_the_end() {
        let mut input: &[u8] = &[1, 4, 0];
        assert!(read_frame(&mut input).is_err());
    }
}
