//! Glob matching of permission patterns, as `Wildcard.match` does it in the TypeScript.
//!
//! `*` matches any run of characters, `?` one character. A trailing ` *` also matches the command without its arguments,
//! so `git *` allows `git`. Backslashes count as slashes. The match is linear in the length of the text: a pattern from
//! the user's settings can never make a check slow.
//!
//! The text is compared in UTF-16 code units, as JavaScript does: `?` matches one code unit, so it does not match an
//! emoji, which is two code units. A character-based match would allow what the TypeScript refuses.

use crate::js;
use crate::platform::Platform;

/// Matches `input` against `pattern`, with or without case.
pub fn matches(input: &str, pattern: &str, ignore_case: bool) -> bool {
    let text = fold(&input.replace('\\', "/"), ignore_case);
    let glob = fold(&pattern.replace('\\', "/"), ignore_case);
    let text_units = js::code_units(&text);
    if match_glob(&text_units, &js::code_units(&glob)) {
        return true;
    }
    match glob.strip_suffix(" *") {
        Some(without_arguments) => match_glob(&text_units, &js::code_units(without_arguments)),
        None => false,
    }
}

/// Matches with the case rule of `platform`, which is what `Wildcard.match` uses when no case is given.
pub fn matches_on(platform: Platform, input: &str, pattern: &str) -> bool {
    matches(input, pattern, platform.is_windows())
}

fn fold(value: &str, ignore_case: bool) -> String {
    if ignore_case { value.to_lowercase() } else { value.to_string() }
}

// Linear-time glob. It only ever retreats to the last star, so a long input that does not match cannot be slow.
fn match_glob(input: &[u16], pattern: &[u16]) -> bool {
    let star_symbol = u16::from(b'*');
    let any_symbol = u16::from(b'?');
    let mut i = 0;
    let mut p = 0;
    let mut star: Option<usize> = None;
    let mut mark = 0;
    while i < input.len() {
        if p < pattern.len() && pattern[p] == star_symbol {
            star = Some(p);
            p += 1;
            mark = i;
        } else if p < pattern.len() && (pattern[p] == any_symbol || pattern[p] == input[i]) {
            p += 1;
            i += 1;
        } else if let Some(last_star) = star {
            p = last_star + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == star_symbol {
        p += 1;
    }
    p == pattern.len()
}
