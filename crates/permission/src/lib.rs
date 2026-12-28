//! Permission rules: what a tool may do without asking, and what it may never do.
//!
//! This crate is the Rust form of YukiOshi's permission rules. The TypeScript is the specification: every function here
//! gives the same answer as its TypeScript counterpart for the same input, and the golden tests check that against
//! cases the TypeScript produced. The service that stores approvals, asks people and emits events is not here yet.
//!
//! Modules, in the order the TypeScript builds them up:
//! - [`wildcard`] and [`own_name`]: pattern matching and the names saved before 0.5.1.
//! - [`rule`], [`policy`]: rules, and the layered policy that evaluates them.
//! - [`mcp_parameters`], [`private_address`], [`risk`], [`mode`], [`ceiling`], [`saved`]: the rules of individual checks.
//! - [`shell_words`], [`unreadable_command`], [`guards`]: the reading of shell commands and the hard safety blocks.
#![forbid(unsafe_code)]

pub mod ceiling;
pub mod error;
pub mod guards;
pub mod js;
pub mod mcp_parameters;
pub mod mode;
pub mod names;
pub mod own_name;
pub mod platform;
pub mod policy;
pub mod private_address;
pub mod risk;
pub mod rule;
pub mod saved;
pub mod shell_words;
pub mod unreadable_command;
pub mod wildcard;

pub use error::Error;
pub use platform::Platform;
pub use policy::{Options, Policy};
pub use rule::{Effect, Mode, Rule};
