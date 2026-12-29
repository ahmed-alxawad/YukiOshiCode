//! OKLCH colour math and WCAG contrast. The operations keep the order of the TypeScript original so that generated
//! colours round to the same 8-bit values.

use crate::color::Rgba;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

/// Converts a colour with channels in 0..=1 to OKLCH.
pub fn rgb_to_oklch(red: f64, green: f64, blue: f64) -> Oklch {
    let linear_red = srgb_to_linear(red);
    let linear_green = srgb_to_linear(green);
    let linear_blue = srgb_to_linear(blue);
    let l_root =
        (0.4122214708 * linear_red + 0.5363325363 * linear_green + 0.0514459929 * linear_blue)
            .cbrt();
    let m_root =
        (0.2119034982 * linear_red + 0.6806995451 * linear_green + 0.1073969566 * linear_blue)
            .cbrt();
    let s_root =
        (0.0883024619 * linear_red + 0.2817188376 * linear_green + 0.6299787005 * linear_blue)
            .cbrt();
    let lightness = 0.2104542553 * l_root + 0.793617785 * m_root - 0.0040720468 * s_root;
    let a = 1.9779984951 * l_root - 2.428592205 * m_root + 0.4505937099 * s_root;
    let b = 0.0259040371 * l_root + 0.7827717662 * m_root - 0.808675766 * s_root;
    let chroma = (a * a + b * b).sqrt();
    let angle = b.atan2(a).to_degrees();
    Oklch { l: lightness, c: chroma, h: if angle < 0.0 { angle + 360.0 } else { angle } }
}

/// OKLCH of an opaque or translucent colour; alpha is not part of the conversion.
pub fn to_oklch(color: Rgba) -> Oklch {
    let (red, green, blue) = channels(color);
    rgb_to_oklch(red, green, blue)
}

/// The colour's red, green and blue as fractions of 255, the way the TypeScript colour type stores them.
pub fn channels(color: Rgba) -> (f64, f64, f64) {
    (f64::from(color.r) / 255.0, f64::from(color.g) / 255.0, f64::from(color.b) / 255.0)
}

/// The colour as `#rrggbb`, fitted into the sRGB gamut first.
pub fn oklch_to_hex(color: Oklch) -> String {
    let rgb = oklch_to_rgb(fit(color));
    let byte = |value: f64| format!("{:02x}", (clamp(value, 0.0, 1.0) * 255.0).round() as u8);
    format!("#{}{}{}", byte(rgb[0]), byte(rgb[1]), byte(rgb[2]))
}

/// The WCAG contrast ratio between two colours. Alpha is ignored, as in the TypeScript code.
pub fn contrast(first: Rgba, second: Rgba) -> f64 {
    let luminance = |color: Rgba| {
        let (red, green, blue) = channels(color);
        0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
    };
    let (lighter, darker) = {
        let (a, b) = (luminance(first), luminance(second));
        if a >= b { (a, b) } else { (b, a) }
    };
    (lighter + 0.05) / (darker + 0.05)
}

fn channel(value: f64) -> f64 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn srgb_to_linear(value: f64) -> f64 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(value: f64) -> f64 {
    if value <= 0.0031308 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}

fn oklch_to_rgb(color: Oklch) -> [f64; 3] {
    let a = color.c * ((color.h * std::f64::consts::PI) / 180.0).cos();
    let b = color.c * ((color.h * std::f64::consts::PI) / 180.0).sin();
    let l_root = color.l + 0.3963377774 * a + 0.2158037573 * b;
    let m_root = color.l - 0.1055613458 * a - 0.0638541728 * b;
    let s_root = color.l - 0.0894841775 * a - 1.291485548 * b;
    let l = l_root * l_root * l_root;
    let m = m_root * m_root * m_root;
    let s = s_root * s_root * s_root;
    [
        linear_to_srgb(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
        linear_to_srgb(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
        linear_to_srgb(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s),
    ]
}

fn in_gamut(rgb: [f64; 3]) -> bool {
    rgb.iter().all(|&value| (0.0..=1.0).contains(&value))
}

/// Lowers chroma until the colour is inside the sRGB gamut; a colour that never fits loses all chroma.
fn fit(color: Oklch) -> Oklch {
    let base = Oklch { l: clamp(color.l, 0.0, 1.0), c: color.c.max(0.0), h: hue(color.h) };
    if in_gamut(oklch_to_rgb(base)) {
        return base;
    }
    (0..24)
        .map(|index| Oklch { c: base.c * 0.9_f64.powf((index + 1) as f64), ..base })
        .find(|candidate| in_gamut(oklch_to_rgb(*candidate)))
        .unwrap_or(Oklch { c: 0.0, ..base })
}

fn hue(value: f64) -> f64 {
    ((value % 360.0) + 360.0) % 360.0
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}
