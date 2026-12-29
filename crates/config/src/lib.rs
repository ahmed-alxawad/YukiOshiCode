//! Finds, reads and merges the settings files of a user and a project.
//!
//! Settings are JSON with comments and trailing commas. Keys this loader does not know are kept as written, so nothing
//! a user wrote is lost; an untrusted project keeps only what `untrusted` allows.
#![forbid(unsafe_code)]

pub mod agent_definition;
pub mod agent_tools;
pub mod discovery;
pub mod environment;
pub mod error;
pub mod jsonc;
pub mod legacy;
pub mod load;
pub mod markdown;
pub mod normalize;
pub mod paths;
pub mod policy;
pub mod schema;
pub mod session_agents;
pub mod substitute;
pub mod trust;
pub mod untrusted;
pub mod yaml;

pub use error::ConfigError;
