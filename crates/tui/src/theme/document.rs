//! Theme documents: V2 documents checked against the schema, V1 sources migrated to V2, mode selection, and
//! resolution to colours.

use serde_json::Value;

use super::error::ThemeError;
use super::expand::{expand_theme, merge_theme};
use super::migrate_new_designs::migrate_v1_new_designs;
use super::migrate_v1::migrate_v1;
use super::resolve::resolve_expanded;
use super::schema::{decode_document, offending_value};
use super::{Mode, Object, Theme};

/// A validated theme document in its V2 form: `base` plus a `light` and/or `dark` mode.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeDocument {
    root: Object,
}

impl ThemeDocument {
    pub(crate) fn from_root(root: Object) -> Self {
        Self { root }
    }

    /// The modes this document defines, light first.
    pub fn modes(&self) -> Vec<Mode> {
        [Mode::Light, Mode::Dark]
            .into_iter()
            .filter(|mode| self.root.contains_key(mode_key(*mode)))
            .collect()
    }

    /// The requested mode when the document has it, otherwise the first mode it has.
    pub fn select_mode(&self, requested: Mode) -> Option<Mode> {
        let modes = self.modes();
        if modes.contains(&requested) { Some(requested) } else { modes.first().copied() }
    }
}

fn mode_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => "light",
        Mode::Dark => "dark",
    }
}

/// Checks a V2 document. Any failure, including a colour reference that does not resolve in one of its modes, is
/// reported as `Invalid theme: <name> <value> is an invalid value`, as the TypeScript code does.
pub fn parse_theme_document(input: &Value, name: &str) -> Result<ThemeDocument, ThemeError> {
    let root = decode_document(input).map_err(|fail| invalid(name, &fail.message()))?;
    let document = ThemeDocument::from_root(root);
    for mode in document.modes() {
        resolve(&document, mode).map_err(|error| invalid(name, &error.to_string()))?;
    }
    Ok(document)
}

fn invalid(name: &str, message: &str) -> ThemeError {
    ThemeError::Invalid { name: name.to_owned(), value: offending_value(message) }
}

/// Reads a theme source: a V1 file (one with a `theme` field) is migrated, anything else is a V2 document. With
/// `new_designs`, V1 files use the new-designs migration.
pub fn parse_theme(
    source: &Value,
    name: &str,
    new_designs: bool,
) -> Result<ThemeDocument, ThemeError> {
    let is_v1 = source.as_object().is_some_and(|map| map.contains_key("theme"));
    match (is_v1, new_designs) {
        (false, _) => parse_theme_document(source, name),
        (true, false) => migrate_v1(source),
        (true, true) => migrate_v1_new_designs(source),
    }
}

/// Resolves one mode of a document to colours. A mode the document lacks falls back to its first mode.
pub fn resolve(document: &ThemeDocument, mode: Mode) -> Result<Theme, ThemeError> {
    let selected = document.select_mode(mode).ok_or(ThemeError::NoMode)?;
    let base = document.root.get("base").unwrap_or(&Value::Null);
    let definition = document.root.get(mode_key(selected)).unwrap_or(&Value::Null);
    let merged = merge_theme(&[base, definition]);
    resolve_expanded(&expand_theme(&merged))
}
