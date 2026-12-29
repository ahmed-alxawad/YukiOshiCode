//! Ordering of paths and names that matches JavaScript's `localeCompare` for printable ASCII.
//! The order of punctuation, digits, then letters with lowercase first on a tie is the ICU root order.
//! Non-ASCII characters sort after the ASCII letters by code point; that is not ICU, and is noted in the report.

use std::cmp::Ordering;

/// Punctuation in ICU order, then digits. Letters are placed after these by `primary`.
const SYMBOLS: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789";

/// Primary weight: letters compare without case, so "a" and "A" are equal at this level.
fn primary(c: char) -> u32 {
    if let Some(index) = SYMBOLS.find(c) {
        return index as u32;
    }
    if c.is_ascii_alphabetic() {
        return SYMBOLS.len() as u32 + (c.to_ascii_lowercase() as u32 - 'a' as u32);
    }
    1000 + c as u32
}

/// Tertiary weight: lowercase sorts before uppercase when everything else is equal.
fn tertiary(c: char) -> u8 {
    u8::from(c.is_ascii_uppercase())
}

pub fn locale_compare(a: &str, b: &str) -> Ordering {
    let by_primary = a.chars().map(primary).cmp(b.chars().map(primary));
    by_primary.then_with(|| a.chars().map(tertiary).cmp(b.chars().map(tertiary)))
}
