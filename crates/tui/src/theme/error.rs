//! Errors for theme files. The texts match the TypeScript theme package, which golden tests compare against.

use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ThemeError {
    /// A document that does not decode or resolve. `value` is the offending value as the TypeScript code printed it.
    #[error("Invalid theme: {name} {value} is an invalid value")]
    Invalid { name: String, value: String },
    #[error("Circular color reference: {0}")]
    CircularColor(String),
    #[error("Color reference \"{0}\" not found in defs or theme")]
    ColorNotFound(String),
    #[error("Invalid V1 theme color")]
    InvalidV1Color,
    #[error("Invalid V1 theme: {0} is missing")]
    MissingV1Color(String),
    #[error("Invalid theme value at \"{0}\"")]
    InvalidValue(String),
    #[error("Theme reference \"${0}\" was not found")]
    ReferenceNotFound(String),
    #[error("Theme reference \"{value}\" at \"{path}\" is not a color")]
    NotAColor { value: String, path: String },
    #[error("Invalid color \"{value}\" at \"{path}\"")]
    InvalidColor { value: String, path: String },
    #[error("Circular theme reference: {0}")]
    CircularReference(String),
    #[error("Circular hue reference: {0}")]
    CircularHue(String),
    #[error("Hue alias \"{0}\" must reference a hue scale")]
    HueAliasTarget(String),
    #[error("Hue alias \"{0}\" references a missing hue")]
    HueAliasMissing(String),
    #[error("Hue \"{0}\" was not found")]
    HueNotFound(String),
    #[error("Invalid hue color at \"hue.{name}.{step}\"")]
    InvalidHueColor { name: String, step: u16 },
    #[error("Unknown hue step at \"hue.{name}.{step}\"")]
    UnknownHueStep { name: String, step: String },
    #[error("Categorical hue \"{0}\" was not found")]
    CategoricalNotFound(String),
    #[error("Theme must provide at least one mode")]
    NoMode,
    #[error("Could not read theme directory {path}: {source}")]
    ReadDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Could not read theme file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Could not parse theme file {path}: {source}")]
    ParseFile {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}
