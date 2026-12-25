//! The contract between the parts of the agent backend. Every other crate builds against this one.

mod data;
mod parts;
#[cfg(feature = "testing")]
pub mod testing;

pub use data::*;
pub use parts::*;

/// Goes up when a change would break an older client.
pub const PROTOCOL_VERSION: u32 = 1;
