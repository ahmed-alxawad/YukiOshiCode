//! Shortens a long matching line to a window around its first match. TypeScript counts a line's length in UTF-16
//! code units, so the same counts are used here: the output is the same text the TypeScript search shows.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// The longest line the model sees whole, in UTF-16 code units.
pub(crate) const MAX_LINE_UNITS: usize = 2_000;

/// Keeps a line of text whole when it is short, and otherwise a window around the match at byte offset `match_at`.
pub(crate) fn text(line: &str, match_at: usize) -> String {
    if line.len() <= MAX_LINE_UNITS {
        return line.to_owned();
    }
    let units: Vec<u16> = line.encode_utf16().collect();
    if units.len() <= MAX_LINE_UNITS {
        return line.to_owned();
    }
    let at = if line.is_ascii() { match_at } else { units_within_bytes(line, match_at) };
    around(&units, at)
}

/// The same for a line that ripgrep sent as base64 because it is not UTF-8. Bad bytes become U+FFFD.
pub(crate) fn bytes(encoded: &str, match_at: usize) -> Option<String> {
    let raw = STANDARD.decode(encoded).ok()?;
    let decoded = String::from_utf8_lossy(&raw).into_owned();
    if decoded.len() <= MAX_LINE_UNITS {
        return Some(decoded);
    }
    let units: Vec<u16> = decoded.encode_utf16().collect();
    if units.len() <= MAX_LINE_UNITS {
        return Some(decoded);
    }
    let prefix = &raw[..match_at.min(raw.len())];
    let at = String::from_utf8_lossy(prefix).encode_utf16().count();
    Some(around(&units, at))
}

/// How many UTF-16 code units fit in the first `bytes` bytes of `text`. A character that does not fit whole is
/// not counted, as the TypeScript encoder stops before it.
fn units_within_bytes(text: &str, bytes: usize) -> usize {
    let mut used = 0;
    let mut units = 0;
    for character in text.chars() {
        let size = character.len_utf8();
        if used + size > bytes {
            break;
        }
        used += size;
        units += character.len_utf16();
    }
    units
}

/// The window: up to `MAX_LINE_UNITS` units that start near the match, with "..." where text was cut.
fn around(units: &[u16], at: usize) -> String {
    let length = units.len();
    let wanted = MAX_LINE_UNITS / 2;
    let latest_start = length.saturating_sub(MAX_LINE_UNITS);
    let start = at.saturating_sub(wanted).min(latest_start);
    let from = if start < length && is_low_surrogate(units[start]) { start + 1 } else { start };
    let rest = &units[from..];
    let head_len = if rest.len() <= MAX_LINE_UNITS {
        rest.len()
    } else if is_high_surrogate(rest[MAX_LINE_UNITS - 1]) {
        MAX_LINE_UNITS - 1
    } else {
        MAX_LINE_UNITS
    };
    let mut out = String::new();
    if start > 0 {
        out.push_str("...");
    }
    out.push_str(&String::from_utf16_lossy(&rest[..head_len]));
    if rest.len() > MAX_LINE_UNITS {
        out.push_str("...");
    }
    out
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xd800..=0xdbff).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xdc00..=0xdfff).contains(&unit)
}
