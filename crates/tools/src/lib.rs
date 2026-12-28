//! The file tools a model calls: read, write, edit, patch, glob and grep.
//!
//! Each tool is a plain function over a [`Workspace`], with the questions for the user and the rules about
//! protected places behind the traits in [`host`], so this crate holds no permission rules of its own.
#![forbid(unsafe_code)]

pub mod collate;
pub mod diff;
pub mod edit;
pub mod file;
pub mod host;
pub mod output;
pub mod patch;
pub mod read;
pub mod search;
pub mod workspace;
pub mod write;

pub use host::{Ask, Context, Denied, Host, Permissions};
pub use output::{Attachment, ToolError, ToolOutput};
pub use workspace::{External, Kind, Target, Workspace};
