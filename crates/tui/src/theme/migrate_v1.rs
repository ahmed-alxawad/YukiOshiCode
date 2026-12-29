//! Migrates a V1 theme file to the V2 document form. The hue scales are generated from the V1 colours; colours that
//! equal a generated hue step are then written as references to that step.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::{Value, json};

use super::Mode;
use super::Object;
use super::document::ThemeDocument;
use super::error::ThemeError;
use super::oklch::{Oklch, channels, oklch_to_hex, to_oklch};
use super::v1::{V1Theme, resolve_v1};
use crate::color::Rgba;

pub(super) const CHROMATIC: [&str; 7] =
    ["red", "orange", "yellow", "green", "cyan", "blue", "purple"];
/// The V1 colours that name a hue, most important first.
pub(super) const CATEGORICAL_TOKENS: [&str; 7] =
    ["secondary", "accent", "success", "warning", "primary", "error", "info"];
const MINIMUM_CHROMA: f64 = 0.03;
const LIGHT_THRESHOLD: f64 = 0.6;

/// Swatches of each chromatic hue on a light and on a dark page, used to name the hue of a V1 colour.
const LIGHT_SWATCHES: [&str; 7] =
    ["#fca5a5", "#fdba74", "#fde047", "#86efac", "#67e8f9", "#93c5fd", "#d8b4fe"];
const DARK_SWATCHES: [&str; 7] =
    ["#b91c1c", "#c2410c", "#a16207", "#15803d", "#0e7490", "#1d4ed8", "#7e22ce"];

/// Hue angles of the swatches: index 0 for light, 1 for dark.
fn hue_angles() -> &'static [[f64; 7]; 2] {
    static ANGLES: OnceLock<[[f64; 7]; 2]> = OnceLock::new();
    ANGLES.get_or_init(|| {
        let angle = |swatch: &str| Rgba::from_hex(swatch).map_or(0.0, |color| to_oklch(color).h);
        [LIGHT_SWATCHES.map(angle), DARK_SWATCHES.map(angle)]
    })
}

/// The V1 colours that name a hue: the hue scale each one belongs to and how close it is to that hue.
#[derive(Debug, Default)]
pub(super) struct Inferred {
    pub(super) by_hue: BTreeMap<&'static str, (Rgba, f64)>,
    pub(super) by_token: BTreeMap<&'static str, &'static str>,
}

pub(crate) fn migrate_v1(source: &Value) -> Result<ThemeDocument, ThemeError> {
    let light = resolve_v1(source, Mode::Light)?;
    let dark = resolve_v1(source, Mode::Dark)?;
    let light_background = light.get("background")?;
    let dark_background = dark.get("background")?;
    if light_background.a > 0 && dark_background.a > 0 && light_background == dark_background {
        let light_mode = detect_mode(&light)?;
        let dark_mode = detect_mode(&dark)?;
        if light_mode == dark_mode {
            let page = if light_mode == Mode::Light { &light } else { &dark };
            let definition = migrate_mode(page, light_mode)?;
            return Ok(ThemeDocument::from_root(single_mode_root(&definition, light_mode)));
        }
    }
    let light_definition = migrate_mode(&light, Mode::Light)?;
    let dark_definition = migrate_mode(&dark, Mode::Dark)?;
    let mut root = Object::new();
    root.insert("base".to_owned(), Value::Object(base_of(&light_definition)));
    root.insert("light".to_owned(), json!({ "hue": hue_of(&light_definition) }));
    root.insert("dark".to_owned(), Value::Object(dark_definition));
    Ok(ThemeDocument::from_root(root))
}

/// A page that is the same colour in both modes gives one mode only.
fn single_mode_root(definition: &Object, mode: Mode) -> Object {
    let key = if mode == Mode::Light { "light" } else { "dark" };
    let mut root = Object::new();
    root.insert("base".to_owned(), Value::Object(base_of(definition)));
    root.insert(key.to_owned(), json!({ "hue": hue_of(definition) }));
    root
}

/// A definition without its hue scales: the part every mode shares.
pub(super) fn base_of(definition: &Object) -> Object {
    definition
        .iter()
        .filter(|(key, _)| key.as_str() != "hue")
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

pub(super) fn hue_of(definition: &Object) -> Value {
    definition.get("hue").cloned().unwrap_or(Value::Null)
}

/// A colour as the V1 files write it: `#rrggbb`, with `aa` after it unless the colour is opaque.
pub(super) fn hex_text(color: Rgba) -> String {
    if color.a == 255 {
        format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", color.r, color.g, color.b, color.a)
    }
}

/// Two hex digits for an alpha value.
pub(super) fn byte(value: u8) -> String {
    format!("{value:02x}")
}

fn luminance_of(color: Rgba) -> f64 {
    let (red, green, blue) = channels(color);
    0.299 * red + 0.587 * green + 0.114 * blue
}

pub(super) fn detect_mode(theme: &V1Theme) -> Result<Mode, ThemeError> {
    if luminance_of(theme.get("text")?) > luminance_of(theme.get("background")?) {
        Ok(Mode::Dark)
    } else {
        Ok(Mode::Light)
    }
}

/// The text colour on a selected row: the theme's own pick when it has one, otherwise the page colour or black or
/// white against the given background.
pub(super) fn selected_foreground(theme: &V1Theme, background: Rgba) -> Result<Rgba, ThemeError> {
    if theme.has_selected_list_item_text {
        return theme.get("selectedListItemText");
    }
    let page = theme.get("background")?;
    if page.a != 0 {
        return Ok(page);
    }
    Ok(if luminance_of(background) > 0.5 { Rgba::rgb(0, 0, 0) } else { Rgba::rgb(255, 255, 255) })
}

/// The colour of the dialog panel: the panel itself when opaque, otherwise the first visible surface made opaque.
pub(super) fn dialog_background(theme: &V1Theme) -> Result<String, ThemeError> {
    let panel = theme.get("backgroundPanel")?;
    if panel.a == 255 {
        return Ok("$background.raised.base".to_owned());
    }
    let surfaces = ["backgroundPanel", "backgroundMenu", "backgroundElement", "background"];
    let visible = surfaces
        .iter()
        .map(|key| theme.get(key))
        .find(|color| color.as_ref().map_or(true, |color| color.a > 0));
    match visible {
        None => Ok(if luminance_of(theme.get("text")?) > 0.5 {
            "#000000".to_owned()
        } else {
            "#ffffff".to_owned()
        }),
        Some(color) => {
            let color = color?;
            Ok(format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b))
        }
    }
}

/// The hue, if any, of a colour: the chromatic swatch with the closest hue angle. Grey and transparent colours have
/// no hue.
fn infer_hue(color: Rgba) -> Option<(&'static str, f64)> {
    let value = to_oklch(color);
    if color.a == 0 || value.c < MINIMUM_CHROMA {
        return None;
    }
    let reference = if value.l >= LIGHT_THRESHOLD { &hue_angles()[0] } else { &hue_angles()[1] };
    let mut best: Option<(&'static str, f64)> = None;
    for (index, name) in CHROMATIC.iter().enumerate() {
        let distance = hue_distance(value.h, reference[index]);
        if best.is_none_or(|(_, current)| distance < current) {
            best = Some((name, distance));
        }
    }
    best
}

fn hue_distance(first: f64, second: f64) -> f64 {
    let difference = (first - second).abs();
    difference.min(360.0 - difference)
}

/// Names the hue of each V1 colour. A colour that sits on a hue already claimed by a closer colour does not replace it.
/// The accent and primary colours always claim their hue.
pub(super) fn infer_hues(theme: &V1Theme) -> Result<Inferred, ThemeError> {
    let mut inferred = Inferred::default();
    let ordered = [
        ("accent", theme.get("accent")?),
        ("success", theme.get("success")?),
        ("warning", theme.get("warning")?),
        ("primary", theme.get("primary")?),
        ("error", theme.get("error")?),
        ("info", theme.get("info")?),
        ("secondary", theme.get("secondary")?),
    ];
    for (token, color) in ordered {
        let Some((name, distance)) = infer_hue(color) else {
            continue;
        };
        let keep_current =
            inferred.by_hue.get(name).is_some_and(|(_, current)| *current <= distance);
        if !keep_current {
            inferred.by_hue.insert(name, (color, distance));
        }
        inferred.by_token.insert(token, name);
    }
    for (token, color) in [("accent", theme.get("accent")?), ("primary", theme.get("primary")?)] {
        let Some((name, distance)) = infer_hue(color) else {
            continue;
        };
        inferred.by_hue.insert(name, (color, distance));
        inferred.by_token.insert(token, name);
    }
    Ok(inferred)
}

/// The hue names of the categorical tokens, without repeats, in token order.
pub(super) fn categorical_names(inferred: &Inferred) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for token in CATEGORICAL_TOKENS {
        if let Some(name) = inferred.by_token.get(token)
            && !names.iter().any(|existing| existing == name)
        {
            names.push((*name).to_owned());
        }
    }
    names
}

fn migrate_mode(theme: &V1Theme, mode: Mode) -> Result<Object, ThemeError> {
    let selected = hex_text(selected_foreground(theme, theme.get("primary")?)?);
    let destructive = hex_text(selected_foreground(theme, theme.get("error")?)?);
    let inferred = infer_hues(theme)?;
    let categorical = categorical_names(&inferred);
    let mut hue = Object::new();
    hue.insert("gray".to_owned(), Value::Object(neutral_scale(theme)?));
    for name in CHROMATIC {
        if let Some((color, _)) = inferred.by_hue.get(name) {
            hue.insert(name.to_owned(), Value::Object(hue_scale(*color, mode)?));
        }
    }
    let token_hue = |token: &str| {
        let name = inferred.by_token.get(token).map_or("gray", |name| *name);
        format!("$hue.{name}")
    };
    hue.insert("accent".to_owned(), Value::String(token_hue("accent")));
    hue.insert("interactive".to_owned(), Value::String(token_hue("primary")));
    hue.insert("neutral".to_owned(), Value::String("$hue.gray".to_owned()));
    let c = |key: &str| -> Result<String, ThemeError> { Ok(hex_text(theme.get(key)?)) };
    let definition = json!({
        "hue": Value::Object(hue),
        "categorical": if categorical.is_empty() { vec!["neutral".to_owned()] } else { categorical },
        "text": {
            "base": "$hue.neutral.200",
            "muted": "$hue.neutral.400",
            "action": {
                "primary": {
                    "base": "$text.base",
                    "$disabled": "$hue.neutral.400",
                    "$focused": selected,
                    "$selected": "$hue.interactive.200",
                },
                "secondary": { "base": "$text.muted", "$hovered": "$text.base" },
                "destructive": { "base": destructive, "$disabled": "$hue.neutral.400" },
            },
            "formfield": {
                "base": "$hue.neutral.200",
                "$hovered": "$hue.interactive.200",
                "$focused": "$hue.interactive.200",
                "$pressed": "$hue.interactive.200",
                "$disabled": "$hue.neutral.400",
                "$selected": "$hue.interactive.200",
            },
            "feedback": {
                "error": { "base": c("error")? },
                "warning": { "base": c("warning")? },
                "success": { "base": c("success")? },
                "info": { "base": c("info")? },
            },
        },
        "background": {
            "base": "$hue.neutral.800",
            "raised": { "base": "$hue.neutral.700", "high": "$hue.neutral.600", "max": "$hue.neutral.500" },
            "action": {
                "primary": {
                    "base": "transparent",
                    "$hovered": "$hue.neutral.700",
                    "$focused": "$hue.interactive.200",
                    "$selected": "transparent",
                },
                "secondary": { "base": "transparent" },
                "destructive": { "base": c("error")? },
            },
            "formfield": { "base": "$background.base" },
            "feedback": {
                "error": { "base": "$background.base" },
                "warning": { "base": "$background.base" },
                "success": { "base": "$background.base" },
                "info": { "base": "$background.base" },
            },
        },
        "@dialog": {
            "background": {
                "base": dialog_background(theme)?,
                "action": { "primary": { "$hovered": "$background.raised.high" } },
            },
        },
    });
    let Value::Object(mut definition) = definition else {
        return Err(ThemeError::InvalidValue("definition".to_owned()));
    };
    definition.extend(palette_tokens(theme)?);
    Ok(reference_hues(definition))
}

/// The tokens every mode shares: borders, diff, syntax and markdown colours, all taken from the V1 colours.
pub(super) fn palette_tokens(theme: &V1Theme) -> Result<Object, ThemeError> {
    let c = |key: &str| -> Result<String, ThemeError> { Ok(hex_text(theme.get(key)?)) };
    let Value::Object(tokens) = json!({
        "border": { "base": c("border")? },
        "scrollbar": { "base": c("borderActive")? },
        "diff": {
            "text": {
                "added": c("diffAdded")?,
                "removed": c("diffRemoved")?,
                "context": c("diffContext")?,
                "hunkHeader": c("diffHunkHeader")?,
            },
            "background": {
                "added": c("diffAddedBg")?,
                "removed": c("diffRemovedBg")?,
                "context": c("diffContextBg")?,
            },
            "highlight": { "added": c("diffHighlightAdded")?, "removed": c("diffHighlightRemoved")? },
            "lineNumber": {
                "text": c("diffLineNumber")?,
                "background": {
                    "added": c("diffAddedLineNumberBg")?,
                    "removed": c("diffRemovedLineNumberBg")?,
                },
            },
        },
        "syntax": {
            "comment": c("syntaxComment")?,
            "keyword": c("syntaxKeyword")?,
            "function": c("syntaxFunction")?,
            "variable": c("syntaxVariable")?,
            "string": c("syntaxString")?,
            "number": c("syntaxNumber")?,
            "type": c("syntaxType")?,
            "operator": c("syntaxOperator")?,
            "punctuation": c("syntaxPunctuation")?,
        },
        "markdown": {
            "text": c("markdownText")?,
            "heading": c("markdownHeading")?,
            "link": c("markdownLink")?,
            "linkText": c("markdownLinkText")?,
            "code": c("markdownCode")?,
            "blockQuote": c("markdownBlockQuote")?,
            "emphasis": c("markdownEmph")?,
            "strong": c("markdownStrong")?,
            "horizontalRule": c("markdownHorizontalRule")?,
            "listItem": c("markdownListItem")?,
            "listEnumeration": c("markdownListEnumeration")?,
            "image": c("markdownImage")?,
            "imageText": c("markdownImageText")?,
            "codeBlock": c("markdownCodeBlock")?,
        },
    }) else {
        return Err(ThemeError::InvalidValue("palette".to_owned()));
    };
    Ok(tokens)
}

/// Replaces every colour that equals a hue step with a reference to that step. Hue names are indexed first by the
/// chromatic hues, then by the grey and by the three semantic hues, which win.
pub(super) fn reference_hues(definition: Object) -> Object {
    let Some(hues) = definition.get("hue").and_then(Value::as_object).cloned() else {
        return definition;
    };
    let mut scales: BTreeMap<String, Object> = BTreeMap::new();
    let mut references: BTreeMap<String, String> = BTreeMap::new();
    let mut index = |name: &str, overwrite: bool| {
        let Some(scale) = scale_of(&hues, name, &mut scales, &mut Vec::new()) else {
            return;
        };
        for step in ["100", "200", "300", "400", "500", "600", "700", "800", "900"] {
            let Some(color) = scale.get(step).and_then(Value::as_str) else {
                continue;
            };
            let key = color.to_ascii_lowercase();
            if !overwrite && references.contains_key(&key) {
                continue;
            }
            references.insert(key, format!("$hue.{name}.{step}"));
        }
    };
    for name in CHROMATIC {
        index(name, false);
    }
    index("gray", false);
    for name in ["accent", "interactive", "neutral"] {
        index(name, true);
    }
    definition
        .into_iter()
        .map(|(key, value)| {
            let replaced = if key == "hue" || key == "categorical" {
                value
            } else {
                replace_references(value, &references)
            };
            (key, replaced)
        })
        .collect()
}

fn replace_references(value: Value, references: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(text) => match references.get(&text.to_ascii_lowercase()) {
            Some(reference) => Value::String(reference.clone()),
            None => Value::String(text),
        },
        Value::Object(entries) => Value::Object(
            entries
                .into_iter()
                .map(|(key, item)| (key, replace_references(item, references)))
                .collect(),
        ),
        other => other,
    }
}

/// The steps of a hue, following aliases such as `$hue.purple`. A name that loops back on itself has no scale.
fn scale_of(
    hues: &Object,
    name: &str,
    scales: &mut BTreeMap<String, Object>,
    chain: &mut Vec<String>,
) -> Option<Object> {
    if let Some(cached) = scales.get(name) {
        return Some(cached.clone());
    }
    if chain.iter().any(|entry| entry == name) {
        return None;
    }
    match hues.get(name)? {
        Value::Object(steps) => {
            scales.insert(name.to_owned(), steps.clone());
            Some(steps.clone())
        }
        Value::String(alias) => {
            let target = alias
                .strip_prefix("$hue.")
                .filter(|target| !target.is_empty() && !target.contains('.'))?;
            chain.push(name.to_owned());
            let scale = scale_of(hues, target, scales, chain);
            chain.pop();
            let scale = scale?;
            scales.insert(name.to_owned(), scale.clone());
            Some(scale)
        }
        _ => None,
    }
}

/// Nine steps of a chromatic colour: the colour itself at 200 and generated steps around it.
fn hue_scale(color: Rgba, mode: Mode) -> Result<Object, ThemeError> {
    let value = to_oklch(color);
    let anchor = 200.0;
    let endpoint = if mode == Mode::Light { value.l.max(0.97) } else { value.l.min(0.18) };
    let mut scale = Object::new();
    for step in [100u16, 200, 300, 400, 500, 600, 700, 800, 900] {
        let text = if f64::from(step) == anchor {
            hex_text(color)
        } else {
            let progress = (f64::from(step) - anchor) / (900.0 - anchor);
            let generated = oklch_to_hex(Oklch {
                l: value.l + (endpoint - value.l) * progress,
                c: value.c * (1.0 - progress * 0.5),
                h: value.h,
            });
            with_alpha(generated, color.a)
        };
        scale.insert(step.to_string(), Value::String(text));
    }
    Ok(scale)
}

fn with_alpha(hex: String, alpha: u8) -> String {
    if alpha == 255 { hex } else { format!("{hex}{}", byte(alpha)) }
}

/// Nine neutral steps from the page, the panels, the text and the muted text.
fn neutral_scale(theme: &V1Theme) -> Result<Object, ThemeError> {
    let anchors = neutral_anchors(theme)?;
    let mut scale = Object::new();
    for step in [100u16, 200, 300, 400, 500, 600, 700, 800, 900] {
        let exact = anchors.iter().find(|(anchor_step, _)| *anchor_step == step);
        let text = if let Some((_, color)) = exact {
            hex_text(*color)
        } else {
            let (lower, upper) = neutral_neighbours(&anchors, step);
            let amount =
                (f64::from(step) - f64::from(lower.0)) / (f64::from(upper.0) - f64::from(lower.0));
            interpolate(lower.1, upper.1, amount)
        };
        scale.insert(step.to_string(), Value::String(text));
    }
    Ok(scale)
}

/// The two anchors a step lies between, or the two nearest ones when it is outside the anchors.
fn neutral_neighbours(anchors: &[(u16, Rgba)], step: u16) -> ((u16, Rgba), (u16, Rgba)) {
    let first = anchors[0];
    let last = anchors[anchors.len() - 1];
    if step < first.0 {
        return (first, anchors[1]);
    }
    if step > last.0 {
        return (anchors[anchors.len() - 2], last);
    }
    let lower = anchors.iter().rev().find(|anchor| anchor.0 < step).copied().unwrap_or(first);
    let upper = anchors.iter().find(|anchor| anchor.0 > step).copied().unwrap_or(last);
    (lower, upper)
}

fn neutral_anchors(theme: &V1Theme) -> Result<Vec<(u16, Rgba)>, ThemeError> {
    // The element surface falls back to the menu surface in the TypeScript code only when it is absent, which the
    // resolver never allows, so the element surface is always the anchor.
    Ok(vec![
        (200, theme.get("text")?),
        (400, theme.get("textMuted")?),
        (600, theme.get("backgroundElement")?),
        (700, theme.get("backgroundPanel")?),
        (800, theme.get("background")?),
    ])
}

/// Mixes two colours in OKLCH, moving the hue the short way round. Alpha is mixed linearly.
fn interpolate(first: Rgba, second: Rgba, amount: f64) -> String {
    let start = to_oklch(first);
    let end = to_oklch(second);
    let start_hue = if start.h.is_finite() {
        start.h
    } else if end.h.is_finite() {
        end.h
    } else {
        0.0
    };
    let end_hue = if end.h.is_finite() { end.h } else { start_hue };
    let hue_step = ((((end_hue - start_hue) % 360.0) + 540.0) % 360.0) - 180.0;
    let generated = oklch_to_hex(Oklch {
        l: start.l + (end.l - start.l) * amount,
        c: start.c + (end.c - start.c) * amount,
        h: start_hue + hue_step * amount,
    });
    let alpha = (f64::from(first.a) + (f64::from(second.a) - f64::from(first.a)) * amount)
        .round()
        .clamp(0.0, 255.0);
    with_alpha(generated, alpha as u8)
}

/// The mixed colour of two OKLCH values with the same movement as `interpolate`, used by the new-designs migration.
pub(super) fn mix_oklch(start: Oklch, end: Oklch, amount: f64) -> Oklch {
    let start_hue = if start.c > 0.002 { start.h } else { end.h };
    let end_hue = if end.c > 0.002 { end.h } else { start_hue };
    let hue_step = ((((end_hue - start_hue) % 360.0) + 540.0) % 360.0) - 180.0;
    Oklch {
        l: start.l + (end.l - start.l) * amount,
        c: start.c + (end.c - start.c) * amount,
        h: start_hue + hue_step * amount,
    }
}
