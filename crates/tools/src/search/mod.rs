//! The glob and grep tools: find files by name and lines by text. ripgrep walks the tree; this module asks it,
//! reads its answer as a stream, and keeps the protected places out of what the model sees.

mod filter;
mod glob;
mod grep;
mod parse;
mod preview;
mod process;
mod render;
mod scope;

use crate::output::ToolError;
use std::time::Duration;

pub use glob::{DESCRIPTION as GLOB_DESCRIPTION, GlobInput, glob, parameters as glob_parameters};
pub use grep::{DESCRIPTION as GREP_DESCRIPTION, GrepInput, grep, parameters as grep_parameters};

/// The number of results a search returns when the model gives no limit.
pub const DEFAULT_LIMIT: usize = 100;

/// A search that runs longer than this is stopped and reported as timed out.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The model text for a search that ran out of time.
const TIMEOUT_MESSAGE: &str =
    "Search timed out after 30 seconds. Consider using a more specific path or pattern.";

/// Why a ripgrep run failed. The tools turn each one into the message the model sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    TimedOut,
    InvalidGlob(String),
    InvalidPattern(String),
    Other,
}

/// The rows a search keeps, and whether more existed past the limit.
pub(crate) struct Bounded<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

/// Runs a search for `limit + 1` rows, so truncation is known without a second search, and keeps the first `limit`.
pub(crate) fn bounded<T>(
    limit: usize,
    search: impl FnOnce(usize) -> Result<Vec<T>, Failure>,
) -> Result<Bounded<T>, Failure> {
    let mut items = search(limit.saturating_add(1))?;
    let truncated = items.len() > limit;
    items.truncate(limit);
    Ok(Bounded { items, truncated })
}

/// The line that tells the model its results were cut short.
pub(crate) fn truncation_notice(shown: usize) -> String {
    format!(
        "(Results are truncated: showing first {shown} results. Consider using a more specific path or pattern.)"
    )
}

/// The message for a search that ran out of time.
pub(crate) fn timed_out() -> ToolError {
    ToolError::new(TIMEOUT_MESSAGE)
}

/// The limit the model gave, or the default. Zero is refused, as the schema's positive integer is.
pub(crate) fn limit_or_default(limit: Option<u64>) -> Result<usize, ToolError> {
    match limit {
        None => Ok(DEFAULT_LIMIT),
        Some(0) => Err(ToolError::new("limit must be a positive integer")),
        Some(value) => Ok(usize::try_from(value).unwrap_or(usize::MAX)),
    }
}
