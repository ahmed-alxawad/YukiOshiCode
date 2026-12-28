//! The read tool: a text page, a directory listing, or an image or PDF sent as a data URI.
//!
//! A path that is missing is recovered when one file differs only by look-alike characters, and otherwise
//! answered with close names from the same folder. Files are never read past the page that is returned.

mod index;
mod listing;
mod media;
mod recover;
mod render;
mod suggest;
mod text;

use crate::host::Context;
use crate::output::{ToolError, ToolOutput};
use crate::workspace::{self, Target};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

pub use text::{EXCERPT_CHARS, MAX_READ_BYTES, MAX_READ_LINES};

pub const DESCRIPTION: &str = "Read the contents of a file or directory. Supports text files, images, and PDFs. Each text line is prefixed by its 1-based line number as <line>: <content>. The prefix is for reference and is not part of the file content. Directory entries are returned one per line. Use offset and limit to read large files or directories in sections. Prefer one larger read over many small slices, and use grep to find specific content in large files.";

/// The JSON Schema of the input, the same the registry gives the model.
pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {"type": "string", "description": "File or directory to read"},
            "offset": {
                "type": "integer",
                "description": "The line or directory entry to start reading from (1-based)"
            },
            "limit": {
                "type": "integer",
                "exclusiveMinimum": 0,
                "description": "The maximum number of lines or directory entries to read (defaults to and capped at 2000)"
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

/// The page the model asked for, as typed: `offset` may be negative to count back from the end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Page {
    pub offset: Option<i64>,
    pub limit: Option<u64>,
}

/// What a successful read holds before it is rendered for the model.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Content {
    Text(text::TextPage),
    Directory(listing::DirectoryPage),
    Media(media::Media),
}

/// Why a read failed before the model saw anything. `NotFound` starts the recovery of a missing path.
#[derive(Debug)]
pub(crate) enum ReadError {
    NotFound,
    Binary { resource: String },
    MediaTooLarge { resource: String },
    NotFileOrDirectory { resource: String },
    NegativeDirectoryOffset { resource: String },
    Failed,
}

impl ReadError {
    /// The message for the model; an unexpected failure says only which path could not be read.
    fn into_tool(self, input: &str) -> ToolError {
        match self {
            Self::Binary { resource } => {
                ToolError::new(format!("Cannot read binary file: {resource}"))
            }
            Self::MediaTooLarge { resource } => ToolError::new(format!(
                "Media exceeds {} byte ingestion limit: {resource}",
                media::MAX_INGEST_BYTES
            )),
            Self::NotFileOrDirectory { resource } => {
                ToolError::new(format!("Path is not a file or directory: {resource}"))
            }
            Self::NegativeDirectoryOffset { resource } => ToolError::new(format!(
                "A negative offset only works for files, and {resource} is a directory"
            )),
            Self::NotFound | Self::Failed => ToolError::new(format!("Unable to read {input}")),
        }
    }
}

/// Reads what the model asked for. `path` is the path as typed; `offset` and `limit` are the page.
/// A `limit` of zero is refused here as well, because the schema of the registry refuses it first.
pub fn read(
    ctx: &Context<'_>,
    path: &str,
    offset: Option<i64>,
    limit: Option<u64>,
) -> Result<ToolOutput, ToolError> {
    if limit == Some(0) {
        return Err(ToolError::new("Limit must be a positive integer"));
    }
    // Virtual skill:// addresses are not part of this port; they are reported as missing rather than
    // being read as a relative path with an odd name.
    if path.starts_with("skill://") {
        return Err(ToolError::new(format!("File not found: {path}")));
    }
    let page = Page { offset, limit };
    let requested = workspace::authorize_read(ctx, path, None)?;
    let (content, shown) = match read_target(&requested.absolute, &requested.resource, page) {
        Ok(content) => (content, path.to_owned()),
        Err(ReadError::NotFound) => recover_missing(ctx, path, &requested, page)?,
        Err(error) => return Err(error.into_tool(path)),
    };
    Ok(render::output(&shown, offset, content))
}

/// Looks for the file under a name that differs only by look-alike characters, and otherwise explains
/// that the path is missing.
fn recover_missing(
    ctx: &Context<'_>,
    input: &str,
    requested: &Target,
    page: Page,
) -> Result<(Content, String), ToolError> {
    let Some(alternate) = recover::alternate_path(&requested.absolute) else {
        return Err(recover::missing(ctx, input, requested));
    };
    let target = workspace::authorize_read(ctx, &alternate.to_string_lossy(), Some(requested))?;
    match read_target(&target.absolute, &target.resource, page) {
        Ok(Content::Directory(_)) | Err(ReadError::NotFound) => {
            Err(recover::missing(ctx, input, requested))
        }
        Ok(content) => {
            let name = alternate
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok((content, recover::join_like_path(&recover::dirname(input), &name)))
        }
        Err(error) => Err(error.into_tool(input)),
    }
}

/// Reads a file or lists a directory, deciding by what the path is now.
pub(crate) fn read_target(
    absolute: &Path,
    resource: &str,
    page: Page,
) -> Result<Content, ReadError> {
    let meta = fs::metadata(absolute).map_err(classify)?;
    if meta.is_dir() {
        return directory(absolute, resource, page);
    }
    // Named pipes, sockets and devices are refused before they are opened, since opening a pipe waits
    // for a writer and a device may never answer.
    if !meta.is_file() {
        return Err(ReadError::NotFileOrDirectory { resource: resource.to_owned() });
    }
    let mut file = open_file(absolute).map_err(classify)?;
    // A path can change between the check above and the open, so the open itself must not wait for a writer.
    if !file.metadata().map_err(classify)?.is_file() {
        return Err(ReadError::NotFileOrDirectory { resource: resource.to_owned() });
    }
    let size = meta.len();
    let first = read_first_chunk(&mut file)?;
    if let Some(mime) = media::detect(&first).filter(|mime| media::is_media(mime)) {
        if size > media::MAX_INGEST_BYTES {
            return Err(ReadError::MediaTooLarge { resource: resource.to_owned() });
        }
        let bytes = fs::read(absolute).map_err(classify)?;
        return Ok(Content::Media(media::Media::new(mime, resource, bytes)));
    }
    let paged = size > MAX_READ_BYTES as u64 || page.offset.is_some() || page.limit.is_some();
    if !paged {
        if first.contains(&0) {
            return Err(ReadError::Binary { resource: resource.to_owned() });
        }
        if let Some(whole) = text::whole_file(&first) {
            return Ok(Content::Text(whole));
        }
    }
    let stamp = index::Stamp::of(&meta);
    let mut reader = text::LineReader::new(file, absolute, size, stamp, first);
    text::read_page(&mut reader, page).map(Content::Text).map_err(|error| match error {
        text::PageError::Binary => ReadError::Binary { resource: resource.to_owned() },
        text::PageError::Io(error) => classify(error),
    })
}

fn directory(absolute: &Path, resource: &str, page: Page) -> Result<Content, ReadError> {
    if page.offset.is_some_and(|offset| offset < 0) {
        return Err(ReadError::NegativeDirectoryOffset { resource: resource.to_owned() });
    }
    listing::read_directory(absolute, page).map(Content::Directory).map_err(classify)
}

/// The first chunk of a file: enough for the media sniffer and for the whole-file checks of small files.
fn read_first_chunk(file: &mut File) -> Result<Vec<u8>, ReadError> {
    let mut buffer = vec![0; text::CHUNK_BYTES];
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ReadError::Failed),
        }
    }
    buffer.truncate(filled);
    Ok(buffer)
}

/// Opens a file for reading without waiting for a writer, so that a pipe swapped in after the check cannot block.
/// The flag does not change how a regular file reads.
fn open_file(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, 0o4000);
    #[cfg(all(unix, not(target_os = "linux")))]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, 0x0004);
    options.open(path)
}

/// A missing file or folder is `NotFound`; a path whose parent is a file counts as missing too.
fn classify(error: io::Error) -> ReadError {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => ReadError::NotFound,
        _ => ReadError::Failed,
    }
}
