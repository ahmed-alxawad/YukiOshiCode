//! Themes: V2 documents and V1 sources, mode selection, colour resolution, syntax rules, the registry of built-in,
//! custom and system themes, and discovery of theme files.

mod discovery;
mod document;
mod error;
mod expand;
mod hue;
mod migrate_new_designs;
mod migrate_v1;
mod oklch;
mod registry;
mod resolve;
mod schema;
mod syntax;
mod types;
mod v1;

pub use discovery::discover_themes;
pub use document::{ThemeDocument, parse_theme, parse_theme_document, resolve};
pub use error::ThemeError;
pub use hue::{ActionState, HueSource};
pub use oklch::{Oklch, contrast, oklch_to_hex, rgb_to_oklch, to_oklch};
pub use registry::{Selection, ThemeRegistry, current_theme_name, is_theme_source};
pub use syntax::{CodeColors, SyntaxRule, code_rules, generate_syntax};
pub use types::*;

/// A JSON object as the theme code reads it: the document form of every theme.
pub(crate) type Object = serde_json::Map<String, serde_json::Value>;
