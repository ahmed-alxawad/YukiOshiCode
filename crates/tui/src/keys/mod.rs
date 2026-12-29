//! Key bindings: the default table, the parser for key strings, overrides from the
//! config, display text, and the matcher that turns key events into commands.
//!
//! Port of the key-binding part of the TypeScript TUI (config/keybind.ts, the keymap of
//! @opentui/keymap). Differences are listed in the crate notes.

mod defaults;
mod error;
mod format;
mod matcher;
mod named;
mod parse;
mod stroke;
mod table;
mod v1;
mod value;

pub use defaults::{Definition, definition, definitions, leader_default};
pub use error::KeyError;
pub use format::{format_bindings, format_part, format_pieces, format_sequence};
pub use matcher::{DEFAULT_LEADER_TIMEOUT_MS, Matcher, Outcome};
pub use parse::{Parsed, Piece, parse_binding_key};
pub use stroke::{Event, KeyName, Mods, Part, Stroke};
pub use table::{Binding, Keybinds, Leader, unknown_keys};
pub use v1::{command_for, v1_entry};
pub use value::{BindingSpec, BindingValue, KeyInput, decode};
