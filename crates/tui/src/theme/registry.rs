//! The registry of themes: built-in themes, custom theme files and the generated system theme, with the same priority
//! as the TypeScript code (built-in < custom < system), and the selection of a theme with its fallbacks.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

use super::document::{parse_theme, resolve};
use super::error::ThemeError;
use super::types::{Mode, Theme};

/// The themes shipped with the program, with the file each one is read from.
const BUILTIN: [(&str, &str); 35] = [
    ("aura", include_str!("../../assets/themes/aura.json")),
    ("ayu", include_str!("../../assets/themes/ayu.json")),
    ("carbonfox", include_str!("../../assets/themes/carbonfox.json")),
    ("catppuccin", include_str!("../../assets/themes/catppuccin.json")),
    ("catppuccin-frappe", include_str!("../../assets/themes/catppuccin-frappe.json")),
    ("catppuccin-macchiato", include_str!("../../assets/themes/catppuccin-macchiato.json")),
    ("cobalt2", include_str!("../../assets/themes/cobalt2.json")),
    ("cursor", include_str!("../../assets/themes/cursor.json")),
    ("dracula", include_str!("../../assets/themes/dracula.json")),
    ("everforest", include_str!("../../assets/themes/everforest.json")),
    ("flexoki", include_str!("../../assets/themes/flexoki.json")),
    ("github", include_str!("../../assets/themes/github.json")),
    ("gruvbox", include_str!("../../assets/themes/gruvbox.json")),
    ("kanagawa", include_str!("../../assets/themes/kanagawa.json")),
    ("lucent-orng", include_str!("../../assets/themes/lucent-orng.json")),
    ("material", include_str!("../../assets/themes/material.json")),
    ("matrix", include_str!("../../assets/themes/matrix.json")),
    ("mercury", include_str!("../../assets/themes/mercury.json")),
    ("monokai", include_str!("../../assets/themes/monokai.json")),
    ("nightowl", include_str!("../../assets/themes/nightowl.json")),
    ("nord", include_str!("../../assets/themes/nord.json")),
    ("one-dark", include_str!("../../assets/themes/one-dark.json")),
    ("orng", include_str!("../../assets/themes/orng.json")),
    ("osaka-jade", include_str!("../../assets/themes/osaka-jade.json")),
    ("palenight", include_str!("../../assets/themes/palenight.json")),
    ("rosepine", include_str!("../../assets/themes/rosepine.json")),
    ("solarized", include_str!("../../assets/themes/solarized.json")),
    ("synthwave84", include_str!("../../assets/themes/synthwave84.json")),
    ("tokyonight", include_str!("../../assets/themes/tokyonight.json")),
    ("vercel", include_str!("../../assets/themes/vercel.json")),
    ("vesper", include_str!("../../assets/themes/vesper.json")),
    ("yukioshi", include_str!("../../assets/themes/yukioshi.json")),
    ("zenburn", include_str!("../../assets/themes/zenburn.json")),
    ("original", include_str!("../../assets/themes/v2/original.json")),
    ("original-classic", include_str!("../../assets/themes/v2/original-classic.json")),
];

/// Names from before 0.5.2, which saved settings still use.
const RENAMED: [(&str, &str); 3] =
    [("opencode", "original"), ("opencode2", "original"), ("opencode-classic", "original-classic")];

/// The theme a selection resolved to, with its modes and the error that made the selection fall back, if any.
#[derive(Debug)]
pub struct Selection {
    pub name: String,
    pub modes: Vec<Mode>,
    pub mode: Mode,
    pub theme: Theme,
    pub error: Option<ThemeError>,
}

#[derive(Debug, Default)]
pub struct ThemeRegistry {
    builtin: BTreeMap<&'static str, Value>,
    custom: BTreeMap<String, Value>,
    system: Option<Value>,
}

/// Whether a value looks like a theme source: an object with a `theme` (V1) or `base` (V2) field.
pub fn is_theme_source(source: &Value) -> bool {
    source.as_object().is_some_and(|map| map.contains_key("theme") || map.contains_key("base"))
}

/// The theme a saved name means now. A theme of that name in the registry comes first.
pub fn current_theme_name<'a>(registry: &ThemeRegistry, name: &'a str) -> &'a str {
    if registry.source(name).is_some() {
        return name;
    }
    RENAMED.iter().find(|(old, _)| *old == name).map_or(name, |(_, new)| new)
}

impl ThemeRegistry {
    /// A registry with the built-in themes only. The built-in files are checked as JSON when the registry is built.
    pub fn new() -> Result<Self, ThemeError> {
        let mut builtin = BTreeMap::new();
        for (name, text) in BUILTIN {
            let value = serde_json::from_str(text)
                .map_err(|source| ThemeError::ParseFile { path: PathBuf::from(name), source })?;
            builtin.insert(name, value);
        }
        Ok(Self { builtin, custom: BTreeMap::new(), system: None })
    }

    /// Replaces the custom themes. Values that are not theme sources are dropped.
    pub fn set_custom(&mut self, themes: impl IntoIterator<Item = (String, Value)>) {
        self.custom = themes.into_iter().filter(|(_, source)| is_theme_source(source)).collect();
    }

    /// Sets or clears the generated system theme.
    pub fn set_system(&mut self, theme: Option<Value>) {
        self.system = theme;
    }

    /// The source of a theme by its exact name. `system` is the generated theme, or the custom `system` theme, or
    /// yukioshi when neither exists.
    pub fn source(&self, name: &str) -> Option<&Value> {
        if name == "system" {
            return self
                .system
                .as_ref()
                .or_else(|| self.custom.get("system"))
                .or_else(|| self.lookup("yukioshi"));
        }
        self.lookup(name)
    }

    fn lookup(&self, name: &str) -> Option<&Value> {
        self.custom.get(name).or_else(|| self.builtin.get(name))
    }

    /// Whether a theme of this exact name exists. An empty name never does.
    pub fn has_theme(&self, name: &str) -> bool {
        !name.is_empty() && self.source(name).is_some()
    }

    /// Every theme name, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.builtin.keys().map(|name| (*name).to_owned()).collect();
        names.extend(self.custom.keys().cloned());
        names.push("system".to_owned());
        names.sort();
        names.dedup();
        names
    }

    /// Loads a theme by its exact name in one mode. A mode the theme lacks falls back to its first mode. With
    /// `new_designs`, V1 files use the new-designs migration.
    pub fn load(
        &self,
        name: &str,
        requested: Mode,
        new_designs: bool,
    ) -> Result<Selection, ThemeError> {
        let source = self.source(name).ok_or(ThemeError::NoMode)?;
        let (modes, mode, theme) = load_source(source, name, requested, new_designs)?;
        Ok(Selection { name: name.to_owned(), modes, mode, theme, error: None })
    }

    /// The theme the settings name: the alias is applied, a missing theme becomes yukioshi, and a theme that fails to
    /// load falls back to yukioshi with the error kept. The new-designs migration never applies to yukioshi.
    pub fn select(
        &self,
        active: &str,
        requested: Mode,
        new_designs: bool,
    ) -> Result<Selection, ThemeError> {
        let alias = current_theme_name(self, active);
        let name = if self.source(alias).is_some() { alias } else { "yukioshi" };
        match self.load(name, requested, new_designs && name != "yukioshi") {
            Ok(selection) => Ok(selection),
            Err(error) if name == "yukioshi" => Err(error),
            Err(error) => {
                let fallback = self.load("yukioshi", requested, false)?;
                Ok(Selection { error: Some(error), ..fallback })
            }
        }
    }
}

fn load_source(
    source: &Value,
    name: &str,
    requested: Mode,
    new_designs: bool,
) -> Result<(Vec<Mode>, Mode, Theme), ThemeError> {
    let document = parse_theme(source, name, new_designs)?;
    let modes = document.modes();
    let mode = document.select_mode(requested).unwrap_or(requested);
    let theme = resolve(&document, mode)?;
    Ok((modes, mode, theme))
}
