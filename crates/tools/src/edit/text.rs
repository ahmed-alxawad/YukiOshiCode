//! String rules the model's text is compared with, applied the way JavaScript applies them: white space as
//! `\s` defines it, lengths in UTF-16 units, and the typographic folding of the match tiers.

use unicode_normalization::char::is_combining_mark;

/// JavaScript's `\s`: white space and line terminators, which `trim` and `trimEnd` remove as well.
pub fn is_js_space(value: char) -> bool {
    matches!(
        value,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

pub fn trim_end_js(text: &str) -> &str {
    text.trim_end_matches(is_js_space)
}

pub fn trim_js(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// The length JavaScript reports for the text, which counts UTF-16 units.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// One character with the typographic variants folded the way the match tiers fold them. Every variant maps to
/// exactly one character, so positions in the text stay the same.
pub fn fold(value: char) -> char {
    match value {
        '\u{2018}'..='\u{201b}' => '\'',
        '\u{201c}'..='\u{201f}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{a0}' | '\u{2002}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => ' ',
        other => other,
    }
}

/// The text with every character folded.
pub fn folded(text: &str) -> String {
    text.chars().map(fold).collect()
}

/// Whether two lines are the same once trailing white space is ignored and the variants are folded.
pub fn same_line(left: &str, right: &str) -> bool {
    trim_end_js(left).chars().map(fold).eq(trim_end_js(right).chars().map(fold))
}

/// The key a line is compared with in the hint: folded, with runs of white space made one space and the ends
/// removed.
pub fn hint_key(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut pending_space = false;
    for value in line.chars().map(fold) {
        if is_js_space(value) {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(value);
    }
    out
}

/// Whether a key holds a letter or a digit, so that lines such as `}` or `---` do not vote in the hint.
/// The letter test is `is_alphabetic` without combining marks, which differs from the Unicode letter category
/// only for a few symbols that are classed as alphabetic.
pub fn has_letter_or_digit(key: &str) -> bool {
    key.chars()
        .any(|value| (value.is_alphabetic() && !is_combining_mark(value)) || value.is_numeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_counts_astral_characters_twice() {
        assert_eq!(utf16_len("a\u{1F600}b"), 4);
    }

    #[test]
    fn folding_keeps_one_character_per_variant() {
        assert_eq!(folded("\u{201c}it\u{2019}s\u{201d} \u{2014} x\u{a0}y"), "\"it's\" - x y");
    }

    #[test]
    fn hint_key_collapses_white_space() {
        assert_eq!(hint_key("  a\t\tb  c "), "a b c");
    }
}
