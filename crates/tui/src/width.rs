//! How many terminal cells a piece of text takes.
//!
//! The rules follow `Bun.stringWidth` with its defaults: escape sequences
//! take no cells, control characters take none, ambiguous East Asian
//! characters take one, and emoji sequences take two.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

const ZERO_WIDTH_JOINER: char = '\u{200D}';
const VARIATION_SELECTOR_16: char = '\u{FE0F}';
const COMBINING_KEYCAP: char = '\u{20E3}';

/// Cells for one grapheme cluster (what a person sees as one character).
pub fn grapheme_width(grapheme: &str) -> usize {
    if grapheme.is_ascii() {
        return grapheme.chars().map(ascii_width).sum();
    }
    if is_flag(grapheme) || is_emoji_sequence(grapheme) {
        return 2;
    }
    grapheme.chars().map(|c| UnicodeWidthChar::width(c).unwrap_or(0)).sum()
}

/// Cells for a whole string. Escape sequences are skipped.
pub fn string_width(text: &str) -> usize {
    let visible = strip_escapes(text);
    if visible.is_ascii() {
        return visible.chars().map(ascii_width).sum();
    }
    visible.graphemes(true).map(grapheme_width).sum()
}

fn ascii_width(character: char) -> usize {
    if (' '..='~').contains(&character) { 1 } else { 0 }
}

/// Two regional indicators make one flag, which is two cells wide.
fn is_flag(grapheme: &str) -> bool {
    let mut chars = grapheme.chars();
    let regional = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    matches!((chars.next(), chars.next(), chars.next()), (Some(a), Some(b), None) if regional(a) && regional(b))
}

/// Emoji joined with a zero-width joiner, forced into emoji style with VS16,
/// closed with a combining keycap or given a skin tone are drawn as one two-cell glyph.
fn is_emoji_sequence(grapheme: &str) -> bool {
    let marked = grapheme.contains(ZERO_WIDTH_JOINER)
        || grapheme.contains(VARIATION_SELECTOR_16)
        || grapheme.contains(COMBINING_KEYCAP)
        || grapheme.chars().any(|c| ('\u{1F3FB}'..='\u{1F3FF}').contains(&c));
    marked
        && grapheme
            .chars()
            .next()
            .is_some_and(|base| base as u32 >= 0x2000 || base.is_ascii_digit())
}

/// Removes CSI and OSC sequences and two-character escapes.
fn strip_escapes(text: &str) -> Cow<'_, str> {
    if !text.contains('\u{1b}') {
        return Cow::Borrowed(text);
    }
    let mut kept = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\u{1b}' {
            kept.push(character);
            continue;
        }
        match chars.next() {
            Some('[') => skip_until(&mut chars, |c| ('\u{40}'..='\u{7e}').contains(&c)),
            Some(']') => skip_osc(&mut chars),
            _ => {}
        }
    }
    Cow::Owned(kept)
}

fn skip_until(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, end: impl Fn(char) -> bool) {
    for character in chars.by_ref() {
        if end(character) {
            return;
        }
    }
}

/// An OSC sequence ends with BEL or with ESC backslash.
fn skip_osc(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(character) = chars.next() {
        if character == '\u{7}' {
            return;
        }
        if character == '\u{1b}' {
            chars.next();
            return;
        }
    }
}
