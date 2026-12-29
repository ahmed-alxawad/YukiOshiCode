//! The session view: the transcript of one session, drawn into a terminal area.
//!
//! `model` holds plain data, `style` the colours, spacing and symbols,
//! `layout` and `tools` turn messages into rows, `collapse` shortens tool
//! output, and `session` keeps the laid-out rows and the scroll position.

pub mod collapse;
pub mod layout;
pub mod model;
pub mod session;
pub mod style;
pub mod tools;

pub use model::{Assistant, Footer, Message, Part, Status, Tool, ToolKind};
pub use session::SessionView;
pub use style::{SPACING, SYMBOLS, ViewStyle};
pub(crate) use tools::diff_preview;
