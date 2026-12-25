//! Starts and drives a browser for a session over the DevTools protocol.
//!
//! The permission decision is made by the client before a command arrives here.

pub mod actions;
pub mod cdp;
pub mod outline;
pub mod policy;
pub mod proxy;
