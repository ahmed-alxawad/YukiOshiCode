//! Text helpers that follow the JavaScript rules the patch format was written against: what `trim` removes,
//! and the Unicode normalization used when a line is compared loosely.

use unicode_normalization::UnicodeNormalization;

/// The characters `String.prototype.trim` removes: white space, line terminators and the byte order mark.
pub fn is_js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_js_space)
}

/// The text with the Unicode forms and look-alike punctuation of a line folded to plain ones, so that a patch
/// typed with straight quotes and ASCII dashes still finds the typographic text of the file.
pub fn fold(text: &str) -> String {
    text.nfc()
        .map(|c| match c {
            '\u{2018}'..='\u{201b}' => '\'',
            '\u{201c}'..='\u{201f}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{a0}' | '\u{2002}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}
