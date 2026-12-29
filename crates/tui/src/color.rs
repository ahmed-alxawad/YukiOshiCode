//! One colour value shared by themes, text and views.

use ratatui::style::Color;

/// An 8-bit colour with alpha. An alpha of zero means "leave the terminal's own colour".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba::new(0, 0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::new(r, g, b, 255)
    }

    /// Reads `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`; anything else is `None`.
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let wide: String = match digits.len() {
            3 | 4 => digits.chars().flat_map(|c| [c, c]).collect(),
            6 | 8 => digits.to_owned(),
            _ => return None,
        };
        let byte = |at: usize| u8::from_str_radix(wide.get(at..at + 2)?, 16).ok();
        let alpha = if wide.len() == 8 { byte(6)? } else { 255 };
        Some(Self::new(byte(0)?, byte(2)?, byte(4)?, alpha))
    }

    /// Always `#rrggbbaa`, the form the golden files use.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
    }

    /// What this colour looks like painted on top of `under`.
    pub fn over(self, under: Rgba) -> Rgba {
        let alpha = u32::from(self.a);
        let mix = |top: u8, bottom: u8| {
            ((u32::from(top) * alpha + u32::from(bottom) * (255 - alpha) + 127) / 255) as u8
        };
        Rgba::new(
            mix(self.r, under.r),
            mix(self.g, under.g),
            mix(self.b, under.b),
            self.a.max(under.a),
        )
    }

    pub fn to_color(self) -> Color {
        if self.a == 0 { Color::Reset } else { Color::Rgb(self.r, self.g, self.b) }
    }
}
