//! YukiOshi's local HTTP front server.
//!
//! The front listens on 127.0.0.1 only. It checks the host, origin, Fetch Metadata and credentials of every
//! request, answers the routes it owns, and hands every other request to one upstream TypeScript service.
#![forbid(unsafe_code)]

pub mod auth;
pub mod cli;
pub mod config;
pub mod cors;
pub mod error;
pub mod front;
pub mod info;
pub mod proxy;
pub mod request_site;
pub mod response;
pub mod routes;
pub mod server;
pub mod service_file;
pub mod sse;
pub mod status;
pub mod target;

pub use config::{Secret, ServerConfig, Upstream};
pub use error::ServerError;
pub use server::{Running, start};
pub use status::State;
