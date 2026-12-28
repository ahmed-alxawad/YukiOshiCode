//! The order `localeCompare` gives names, so lists read the same as before: punctuation, then digits, then
//! letters; case and accents only decide between otherwise equal names, lower case first.

use std::cmp::Ordering;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

const PUNCTUATION: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

fn primary(value: char) -> (u8, u32) {
    if let Some(index) = PUNCTUATION.chars().position(|item| item == value) {
        (0, u32::try_from(index).unwrap_or(u32::MAX))
    } else if value.is_numeric() {
        (1, u32::from(value))
    } else {
        (2, value.to_lowercase().next().map_or(u32::from(value), u32::from))
    }
}

/// Letters without their accents; ligatures and other compatibility forms spelled out, and `ß` as `ss`.
fn base(text: &str) -> impl Iterator<Item = char> + '_ {
    text.nfkd()
        .filter(|value| !is_combining_mark(*value))
        .flat_map(|value| match value {
            'ß' => ['s', 's'],
            'ẞ' => ['S', 'S'],
            // A name cannot hold NUL, so it marks the unused place.
            other => [other, '\0'],
        })
        .filter(|value| *value != '\0')
}

fn marks(text: &str) -> impl Iterator<Item = char> + '_ {
    text.nfd().filter(|value| is_combining_mark(*value))
}

pub fn compare(left: &str, right: &str) -> Ordering {
    base(left)
        .map(primary)
        .cmp(base(right).map(primary))
        .then_with(|| marks(left).cmp(marks(right)))
        .then_with(|| base(left).map(char::is_uppercase).cmp(base(right).map(char::is_uppercase)))
        .then_with(|| left.cmp(right))
}
