//! Starts and drives a browser for a session over the DevTools protocol.
//!
//! The permission decision is made by the client before a command arrives here.

pub mod actions;
pub mod cdp;
pub mod contract;
pub mod downloads;
pub mod error;
pub mod gate;
pub mod interfaces;
pub mod launch;
pub mod login;
pub mod mcp;
pub mod outline;
pub mod page;
pub mod passkey;
pub mod policy;
pub mod proxy;
pub mod session;
pub mod tabs;
pub mod tools;
