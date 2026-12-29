//! Reads a V1 theme file: its colour references and its per-mode colours, resolved to plain colours.

use std::collections::BTreeMap;

use serde_json::Value;

use super::Mode;
use super::error::ThemeError;
use crate::color::Rgba;

/// The keys of a V1 theme that hold colours. `selectedListItemText`, `backgroundMenu` and `thinkingOpacity` have
/// fallbacks and are read separately.
const FALLBACK_KEYS: [&str; 3] = ["selectedListItemText", "backgroundMenu", "thinkingOpacity"];

/// The resolved colours of one mode of a V1 theme. Missing colours are reported when they are read.
#[derive(Debug, Clone, Default)]
pub(crate) struct V1Theme {
    colors: BTreeMap<String, Rgba>,
    pub(crate) has_selected_list_item_text: bool,
}

impl V1Theme {
    pub(crate) fn get(&self, key: &str) -> Result<Rgba, ThemeError> {
        self.colors.get(key).copied().ok_or_else(|| ThemeError::MissingV1Color(key.to_owned()))
    }
}

/// The 16 standard ANSI colours, as the TypeScript table has them.
const ANSI_BASIC: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x00],
    [0x80, 0x00, 0x00],
    [0x00, 0x80, 0x00],
    [0x80, 0x80, 0x00],
    [0x00, 0x00, 0x80],
    [0x80, 0x00, 0x80],
    [0x00, 0x80, 0x80],
    [0xc0, 0xc0, 0xc0],
    [0x80, 0x80, 0x80],
    [0xff, 0x00, 0x00],
    [0x00, 0xff, 0x00],
    [0xff, 0xff, 0x00],
    [0x00, 0x00, 0xff],
    [0xff, 0x00, 0xff],
    [0x00, 0xff, 0xff],
    [0xff, 0xff, 0xff],
];

/// An ANSI palette index (0 to 255) as an opaque colour. Out-of-range codes are black, as in the TypeScript code.
pub(crate) fn ansi(code: f64) -> Rgba {
    if code.fract() != 0.0 || code < 0.0 {
        return Rgba::rgb(0, 0, 0);
    }
    let code = code as usize;
    if code < 16 {
        let [r, g, b] = ANSI_BASIC[code];
        return Rgba::rgb(r, g, b);
    }
    if code < 232 {
        let index = code - 16;
        let level = |part: usize| -> u8 { if part == 0 { 0 } else { (part * 40 + 55) as u8 } };
        return Rgba::rgb(level(index / 36), level((index / 6) % 6), level(index % 6));
    }
    if code < 256 {
        let gray = ((code - 232) * 10 + 8) as u8;
        return Rgba::rgb(gray, gray, gray);
    }
    Rgba::rgb(0, 0, 0)
}

/// Resolves a V1 theme for one mode. Colour references may name `defs` or other theme colours; cycles are errors.
pub(crate) fn resolve_v1(theme: &Value, mode: Mode) -> Result<V1Theme, ThemeError> {
    let mode_key = if mode == Mode::Light { "light" } else { "dark" };
    let entries = theme
        .get("theme")
        .and_then(Value::as_object)
        .ok_or_else(|| ThemeError::MissingV1Color("theme".to_owned()))?;
    let defs = theme.get("defs").and_then(Value::as_object);
    let reader = ColorReader { defs, entries, mode_key };
    let mut colors = BTreeMap::new();
    for (key, value) in entries {
        if FALLBACK_KEYS.contains(&key.as_str()) {
            continue;
        }
        colors.insert(key.clone(), reader.resolve(value, &mut Vec::new())?);
    }
    let has_selected_list_item_text = entries.get("selectedListItemText").is_some();
    let selected = match entries.get("selectedListItemText") {
        Some(value) => reader.resolve(value, &mut Vec::new())?,
        None => colors
            .get("background")
            .copied()
            .ok_or_else(|| ThemeError::MissingV1Color("background".to_owned()))?,
    };
    colors.insert("selectedListItemText".to_owned(), selected);
    let menu = match entries.get("backgroundMenu").filter(|value| is_truthy(Some(value))) {
        Some(value) => reader.resolve(value, &mut Vec::new())?,
        None => colors
            .get("backgroundElement")
            .copied()
            .ok_or_else(|| ThemeError::MissingV1Color("backgroundElement".to_owned()))?,
    };
    colors.insert("backgroundMenu".to_owned(), menu);
    Ok(V1Theme { colors, has_selected_list_item_text })
}

fn is_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

struct ColorReader<'a> {
    defs: Option<&'a serde_json::Map<String, Value>>,
    entries: &'a serde_json::Map<String, Value>,
    mode_key: &'static str,
}

impl ColorReader<'_> {
    fn resolve(&self, value: &Value, chain: &mut Vec<String>) -> Result<Rgba, ThemeError> {
        match value {
            Value::String(text) => self.resolve_text(text, chain),
            Value::Number(number) => Ok(ansi(number.as_f64().unwrap_or(0.0))),
            Value::Object(modes) => match modes.get(self.mode_key) {
                Some(next) if !next.is_null() => self.resolve(next, chain),
                _ => Err(ThemeError::InvalidV1Color),
            },
            _ => Err(ThemeError::InvalidV1Color),
        }
    }

    fn resolve_text(&self, text: &str, chain: &mut Vec<String>) -> Result<Rgba, ThemeError> {
        if text == "transparent" || text == "none" {
            return Ok(Rgba::TRANSPARENT);
        }
        if text.starts_with('#') {
            // The TypeScript reader shows a bad hex colour as magenta instead of failing.
            return Ok(Rgba::from_hex(text).unwrap_or(Rgba::rgb(255, 0, 255)));
        }
        if chain.iter().any(|entry| entry == text) {
            let path: Vec<&str> =
                chain.iter().map(String::as_str).chain(std::iter::once(text)).collect();
            return Err(ThemeError::CircularColor(path.join(" -> ")));
        }
        let next = self
            .defs
            .and_then(|defs| defs.get(text))
            .filter(|value| !value.is_null())
            .or_else(|| self.entries.get(text).filter(|value| !value.is_null()))
            .ok_or_else(|| ThemeError::ColorNotFound(text.to_owned()))?;
        chain.push(text.to_owned());
        let color = self.resolve(next, chain);
        chain.pop();
        color
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ansi_codes_map_to_the_standard_and_cube_colours() {
        assert_eq!(ansi(6.0), Rgba::rgb(0, 128, 128));
        assert_eq!(ansi(16.0), Rgba::rgb(0, 0, 0));
        assert_eq!(ansi(231.0), Rgba::rgb(255, 255, 255));
        assert_eq!(ansi(232.0), Rgba::rgb(8, 8, 8));
        assert_eq!(ansi(300.0), Rgba::rgb(0, 0, 0));
    }

    #[test]
    fn a_numeric_colour_is_an_ansi_code_and_list_text_falls_back_to_the_background() {
        let source = json!({ "theme": { "primary": 6, "background": "#000000", "backgroundElement": "#111111" } });
        let theme = resolve_v1(&source, Mode::Dark).expect("fallbacks are present");
        assert_eq!(theme.get("primary").ok(), Some(Rgba::rgb(0, 128, 128)));
        assert_eq!(theme.get("selectedListItemText").ok(), Some(Rgba::rgb(0, 0, 0)));
        assert_eq!(theme.get("backgroundMenu").ok(), Some(Rgba::rgb(17, 17, 17)));
        assert!(!theme.has_selected_list_item_text);
    }

    #[test]
    fn a_bad_hex_colour_reads_as_magenta() {
        let source = json!({ "theme": { "primary": "#12345", "background": "#000000", "backgroundElement": "#000000" } });
        let theme = resolve_v1(&source, Mode::Light).expect("resolves");
        assert_eq!(theme.get("primary").ok(), Some(Rgba::rgb(255, 0, 255)));
    }
}
