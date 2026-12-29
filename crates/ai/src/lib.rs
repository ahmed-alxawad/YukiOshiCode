//! Talks to model providers: builds requests and reads their streamed answers.
#![forbid(unsafe_code)]

pub mod error;
pub mod event;
pub mod http;
pub mod prepare;
pub mod protocol;
pub mod protocols;
pub mod providers;
pub mod shared;
pub mod stream;
pub mod types;

pub use error::{AiError, ErrorKind};
pub use event::{Event, FinishReason, Usage};
pub use protocol::{Compiled, Decoder, Protocol, compile};
pub use types::{Message, Model, Part, Request, Role, ToolChoice, ToolEntry};
