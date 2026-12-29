//! The new-designs migration of V1 themes. It lays the V1 colours out on the steps of the yukioshi theme: text at
//! 100 to 300, the page at 900, raised surfaces at 500 to 700, and each V1 colour anchored at 400.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::Mode;
use super::Object;
use super::document::ThemeDocument;
use super::error::ThemeError;
use super::migrate_v1::{
    CHROMATIC, base_of, byte, categorical_names, detect_mode, dialog_background, hex_text, hue_of,
    infer_hues, mix_oklch, palette_tokens, reference_hues, selected_foreground,
};
use super::oklch::{Oklch, contrast, oklch_to_hex, to_oklch};
use super::v1::{V1Theme, resolve_v1};
use crate::color::Rgba;

/// Lightness, chroma and readability profile of one mode, measured from the yukioshi theme. Only lightness and
/// chroma are taken from it; hues and anchors always come from the V1 theme being migrated.
struct Profile {
    /// Lightness of each surface step above the page.
    surface: &'static [(u16, f64)],
    /// Where muted and faint text sit between the page (0) and the text colour (1).
    text: &'static [(u16, f64)],
    /// Lightness of each chromatic step relative to the neutral step with the same number.
    hue_lightness: &'static [(u16, f64)],
    /// Chroma of each chromatic step as a share of the anchor's chroma.
    hue_chroma: &'static [(u16, f64)],
    /// Step 500 sits this far from the anchor toward step 600.
    hue_mid: f64,
    /// Least share of the text-on-page contrast that text keeps on each background step.
    readable: &'static [(u16, f64)],
    readable_hue: &'static [(u16, f64)],
}

const DARK: Profile = Profile {
    surface: &[(900, 0.0), (800, 0.039), (700, 0.057), (600, 0.11), (500, 0.175), (400, 0.253)],
    text: &[(200, 0.719), (300, 0.538)],
    hue_lightness: &[
        (100, -0.035),
        (200, -0.023),
        (300, -0.003),
        (600, 0.095),
        (700, 0.071),
        (800, 0.024),
        (900, 0.012),
    ],
    hue_chroma: &[
        (100, 0.1),
        (200, 0.24),
        (300, 0.22),
        (500, 0.64),
        (600, 0.2),
        (700, 0.14),
        (800, 0.09),
        (900, 0.07),
    ],
    hue_mid: 0.55,
    readable: &[(800, 0.95), (700, 0.92), (600, 0.81), (500, 0.66), (900, 0.99)],
    readable_hue: &[(600, 0.7), (700, 0.82), (800, 0.92), (900, 0.99)],
};

const LIGHT: Profile = Profile {
    surface: &[
        (900, 0.0),
        (800, -0.015),
        (700, -0.039),
        (600, -0.102),
        (500, -0.145),
        (400, -0.227),
    ],
    text: &[(200, 0.688), (300, 0.484)],
    hue_lightness: &[
        (100, 0.083),
        (200, 0.13),
        (300, 0.116),
        (600, 0.021),
        (700, -0.002),
        (800, -0.004),
        (900, -0.008),
    ],
    hue_chroma: &[
        (100, 0.19),
        (200, 0.12),
        (300, 0.16),
        (500, 0.38),
        (600, 0.17),
        (700, 0.1),
        (800, 0.05),
        (900, 0.02),
    ],
    hue_mid: 0.65,
    readable: &[(800, 0.96), (700, 0.89), (600, 0.74), (500, 0.64), (900, 0.97)],
    readable_hue: &[(600, 0.78), (700, 0.88), (800, 0.93), (900, 0.97)],
};

/// Body text on surfaces and selections should stay comfortable to read even in low-contrast themes.
const MINIMUM_SURFACE_CONTRAST: f64 = 4.5;
const MAXIMUM_DIMMING: f64 = 0.6;

const STEPS: [u16; 9] = [100, 200, 300, 400, 500, 600, 700, 800, 900];

fn profile(mode: Mode) -> &'static Profile {
    if mode == Mode::Light { &LIGHT } else { &DARK }
}

/// The value of a profile entry; a step the profile does not list counts as zero.
fn at(pairs: &[(u16, f64)], step: u16) -> f64 {
    pairs.iter().find(|(key, _)| *key == step).map_or(0.0, |(_, value)| *value)
}

fn is_visible(color: Rgba) -> bool {
    color.a > 0
}

/// A colour as the hex text the document holds, read back as a colour for the contrast check.
fn fitted_rgba(color: Oklch) -> Rgba {
    Rgba::from_hex(&oklch_to_hex(color)).unwrap_or(Rgba::TRANSPARENT)
}

/// The neutral steps of one mode, with what the chromatic steps need from them.
struct Neutral {
    scale: BTreeMap<u16, String>,
    lightness: BTreeMap<u16, f64>,
    page: Oklch,
    page_contrast: f64,
    text: Rgba,
}

impl Neutral {
    /// Pulls a generated colour back toward the page until the text on it keeps enough contrast.
    fn readable(&self, color: Oklch, share: f64) -> Oklch {
        let target = (self.page_contrast * share)
            .max(MINIMUM_SURFACE_CONTRAST.min(self.page_contrast * 0.95));
        let passes = |amount: f64| {
            contrast(self.text, fitted_rgba(mix_oklch(color, self.page, amount))) >= target
        };
        if passes(0.0) {
            return color;
        }
        // Stop short of the page so surfaces and selections stay visible in low-contrast themes.
        if !passes(MAXIMUM_DIMMING) {
            return mix_oklch(color, self.page, MAXIMUM_DIMMING);
        }
        let (mut low, mut high) = (0.0, MAXIMUM_DIMMING);
        for _ in 0..12 {
            let amount = (low + high) / 2.0;
            if passes(amount) {
                high = amount;
            } else {
                low = amount;
            }
        }
        mix_oklch(color, self.page, high)
    }
}

fn neutral_scale(theme: &V1Theme, mode: Mode) -> Result<Neutral, ThemeError> {
    let profile = profile(mode);
    let background = theme.get("background")?;
    let panel = theme.get("backgroundPanel")?;
    let element_raw = theme.get("backgroundElement")?;
    let element =
        [element_raw, theme.get("backgroundMenu")?].into_iter().find(|color| is_visible(*color));
    let reference =
        [(900, Some(background)), (700, Some(panel)), (600, element)].into_iter().find_map(
            |(step, color)| color.filter(|color| is_visible(*color)).map(|color| (step, color)),
        );
    let page_base = match reference {
        Some((_, color)) => to_oklch(color),
        None => {
            to_oklch(if mode == Mode::Dark { Rgba::rgb(0, 0, 0) } else { Rgba::rgb(255, 255, 255) })
        }
    };
    let page_lightness = page_base.l - reference.map_or(0.0, |(step, _)| at(profile.surface, step));
    let tint = |colors: [Option<Rgba>; 3]| {
        colors.into_iter().flatten().find(|color| is_visible(*color)).map_or(page_base, to_oklch)
    };
    let surface_tint = |step: u16| match step {
        900 => tint([Some(background), Some(panel), element]),
        800 | 700 => tint([Some(panel), Some(background), element]),
        _ => tint([element, Some(panel), Some(background)]),
    };
    let text = theme.get("text")?;
    let text_oklch = to_oklch(text);
    let page = Oklch { l: page_lightness, ..surface_tint(900) };
    let page_contrast = contrast(text, fitted_rgba(page));
    let mut neutral =
        Neutral { scale: BTreeMap::new(), lightness: BTreeMap::new(), page, page_contrast, text };
    let mut planned = BTreeMap::new();
    for step in [800, 700, 600, 500, 400] {
        let generated =
            Oklch { l: page_lightness + at(profile.surface, step), ..surface_tint(step) };
        let color = if step == 400 {
            generated
        } else {
            neutral.readable(generated, at(profile.readable, step))
        };
        planned.insert(step, generated.l);
        neutral.lightness.insert(step, color.l);
        neutral.scale.insert(step, oklch_to_hex(color));
    }
    neutral.lightness.insert(900, page_lightness);
    neutral.scale.insert(900, hex_text(background));
    // Transparent V1 surfaces stay transparent so the terminal shows through, as they did before.
    for (step, color) in [(800, panel), (700, panel), (600, element_raw)] {
        if !is_visible(color) {
            neutral.scale.insert(step, hex_text(color));
        }
    }
    neutral.lightness.insert(100, text_oklch.l);
    neutral.scale.insert(100, hex_text(text));
    for step in [200, 300] {
        let generated = mix_oklch(page, text_oklch, at(profile.text, step));
        neutral.lightness.insert(step, generated.l);
        neutral.scale.insert(step, oklch_to_hex(generated));
    }
    // The theme's own muted text sits on whichever text step it is closest to.
    let muted_color = theme.get("textMuted")?;
    let muted = to_oklch(muted_color);
    let lightness_at = |step: u16| neutral.lightness.get(&step).copied().unwrap_or(0.0);
    let muted_step = if (muted.l - lightness_at(200)).abs() <= (muted.l - lightness_at(300)).abs() {
        200
    } else {
        300
    };
    neutral.lightness.insert(muted_step, muted.l);
    neutral.scale.insert(muted_step, hex_text(muted_color));
    for (step, lightness) in planned {
        neutral.lightness.insert(step, lightness);
    }
    Ok(neutral)
}

/// The nine steps of a chromatic colour, generated from the neutral steps around them.
fn hue_scale(color: Rgba, mode: Mode, neutral: &Neutral) -> Object {
    let profile = profile(mode);
    let anchor = to_oklch(color);
    let alpha = color.a;
    let generate = |generated: Oklch| {
        let value = oklch_to_hex(generated);
        if alpha == 255 { value } else { format!("{value}{}", byte(alpha)) }
    };
    let lightness = |step: u16| {
        neutral.lightness.get(&step).copied().unwrap_or(0.0) + at(profile.hue_lightness, step)
    };
    let mut scale = Object::new();
    for step in STEPS {
        let text = if step == 400 {
            hex_text(color)
        } else {
            let generated = Oklch {
                l: if step == 500 {
                    anchor.l + (lightness(600) - anchor.l) * profile.hue_mid
                } else {
                    lightness(step)
                },
                c: anchor.c * at(profile.hue_chroma, step),
                h: anchor.h,
            };
            if (600..=900).contains(&step) {
                generate(neutral.readable(generated, at(profile.readable_hue, step)))
            } else {
                generate(generated)
            }
        };
        scale.insert(step.to_string(), Value::String(text));
    }
    scale
}

fn neutral_object(neutral: &Neutral) -> Object {
    neutral
        .scale
        .iter()
        .map(|(step, text)| (step.to_string(), Value::String(text.clone())))
        .collect()
}

fn migrate_mode(theme: &V1Theme, mode: Mode) -> Result<Object, ThemeError> {
    let neutral = neutral_scale(theme, mode)?;
    let inferred = infer_hues(theme)?;
    let mut hue = Object::new();
    hue.insert("gray".to_owned(), Value::Object(neutral_object(&neutral)));
    for name in CHROMATIC {
        if let Some((color, _)) = inferred.by_hue.get(name) {
            hue.insert(name.to_owned(), Value::Object(hue_scale(*color, mode, &neutral)));
        }
    }
    let token_hue = |token: &str| {
        let name = inferred.by_token.get(token).map_or("gray", |name| *name);
        format!("$hue.{name}")
    };
    hue.insert("accent".to_owned(), Value::String(token_hue("accent")));
    hue.insert("interactive".to_owned(), Value::String(token_hue("primary")));
    hue.insert("neutral".to_owned(), Value::String("$hue.gray".to_owned()));
    let categorical = categorical_names(&inferred);
    let categorical = if categorical.is_empty() { vec!["neutral".to_owned()] } else { categorical };
    let primary = "$hue.interactive.400";
    let destructive = hex_text(selected_foreground(theme, theme.get("error")?)?);
    let c = |key: &str| -> Result<String, ThemeError> { Ok(hex_text(theme.get(key)?)) };
    let definition = json!({
        "hue": Value::Object(hue),
        "categorical": categorical,
        "text": {
            "base": "$hue.neutral.100",
            "muted": "$hue.neutral.200",
            "faint": "$hue.neutral.300",
            "action": {
                "primary": {
                    "base": "$text.base",
                    "$disabled": "$text.faint",
                    "$focused": "$text.base",
                    "$selected": primary,
                },
                "secondary": { "base": "$text.muted", "$hovered": "$text.base", "$focused": "$hue.interactive.200" },
                "destructive": { "base": destructive, "$disabled": "$text.faint" },
            },
            "formfield": {
                "base": "$text.base",
                "$hovered": primary,
                "$focused": primary,
                "$pressed": primary,
                "$disabled": "$text.faint",
                "$selected": primary,
            },
            "feedback": {
                "error": { "base": c("error")? },
                "warning": { "base": c("warning")? },
                "success": { "base": c("success")? },
                "info": { "base": c("info")? },
            },
        },
        "background": {
            "base": "$hue.neutral.900",
            "raised": { "base": "$hue.neutral.700", "high": "$hue.neutral.600", "max": "$hue.neutral.500" },
            "action": {
                "primary": {
                    "base": "transparent",
                    "$hovered": "$hue.neutral.700",
                    "$focused": "$hue.interactive.600",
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
                "action": {
                    "primary": { "$hovered": "$background.raised.max" },
                    "secondary": { "$hovered": "$background.raised.max" },
                },
            },
        },
    });
    let Value::Object(mut definition) = definition else {
        return Err(ThemeError::InvalidValue("definition".to_owned()));
    };
    definition.extend(palette_tokens(theme)?);
    Ok(reference_hues(definition))
}

/// The light dialog sits a step below the page, as the yukioshi theme's does, so rows can hover above it.
fn light_dialog() -> Value {
    json!({
        "background": {
            "base": "$hue.neutral.800",
            "raised": { "high": "$hue.neutral.700" },
            "action": {
                "primary": { "$hovered": "$hue.neutral.600" },
                "secondary": { "$hovered": "$hue.neutral.600" },
            },
        },
    })
}

/// The light-mode entry: its hues, and a dialog that keeps the V1 panel colour unless the panel is opaque.
fn light_overrides(definition: &Object, theme: &V1Theme) -> Result<Object, ThemeError> {
    let mut dialog = light_dialog();
    if theme.get("backgroundPanel")?.a != 255 {
        let base = dialog_background(theme)?;
        if let Some(background) = dialog.get_mut("background").and_then(Value::as_object_mut) {
            background.insert("base".to_owned(), Value::String(base));
        }
    }
    let mut mode = Object::new();
    mode.insert("hue".to_owned(), hue_of(definition));
    mode.insert("@dialog".to_owned(), dialog);
    Ok(mode)
}

pub(crate) fn migrate_v1_new_designs(source: &Value) -> Result<ThemeDocument, ThemeError> {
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
            let mut root = Object::new();
            root.insert("base".to_owned(), Value::Object(base_of(&definition)));
            if light_mode == Mode::Light {
                root.insert(
                    "light".to_owned(),
                    Value::Object(light_overrides(&definition, &light)?),
                );
            } else {
                root.insert("dark".to_owned(), json!({ "hue": hue_of(&definition) }));
            }
            return Ok(ThemeDocument::from_root(root));
        }
    }
    let light_definition = migrate_mode(&light, Mode::Light)?;
    let dark_definition = migrate_mode(&dark, Mode::Dark)?;
    let mut root = Object::new();
    root.insert("base".to_owned(), Value::Object(base_of(&light_definition)));
    root.insert("light".to_owned(), Value::Object(light_overrides(&light_definition, &light)?));
    root.insert("dark".to_owned(), Value::Object(dark_definition));
    Ok(ThemeDocument::from_root(root))
}

#[cfg(test)]
mod tests {
    use super::super::oklch::channels;
    use super::*;

    #[test]
    fn profiles_cover_every_step_they_read() {
        assert_eq!(at(DARK.surface, 400), 0.253);
        assert_eq!(at(LIGHT.hue_chroma, 500), 0.38);
        assert_eq!(at(DARK.hue_lightness, 400), 0.0);
    }

    #[test]
    fn channels_are_fractions_of_255() {
        let (red, _, _) = channels(Rgba::rgb(255, 0, 0));
        assert!((red - 1.0).abs() < 1e-12);
    }
}
