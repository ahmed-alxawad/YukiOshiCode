//! Where words end, with the rules of OpenTUI's native text buffer (utf8.zig): a word ends
//! after a space or one of a few punctuation marks, and where ASCII text meets CJK text.

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BreakKind {
    None,
    Whitespace,
    Punctuation,
    Script,
    /// Between two CJK characters: a row may break there, a word does not end.
    Cjk,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Ascii,
    Cjk,
    Other,
}

fn script_of(c: char) -> Script {
    if c.is_ascii() {
        return if c.is_ascii_alphanumeric() || c == '_' { Script::Ascii } else { Script::Other };
    }
    let cjk = matches!(u32::from(c),
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
        | 0x2A700..=0x2EBEF | 0x2EBF0..=0x2EE5D | 0x2F800..=0x2FA1F
        | 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9D
        | 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF);
    if cjk { Script::Cjk } else { Script::Other }
}

fn own_break(c: char) -> BreakKind {
    match c {
        ' '
        | '\t'
        | '\u{a0}'
        | '\u{1680}'
        | '\u{2000}'..='\u{200b}'
        | '\u{202f}'
        | '\u{205f}'
        | '\u{3000}' => BreakKind::Whitespace,
        '-' | '/' | '\\' | '.' | ',' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '{'
        | '}' | '\u{ad}' | '\u{2010}' | '\u{3001}' | '\u{3002}' | '\u{ff01}' | '\u{ff0c}'
        | '\u{ff1a}' | '\u{ff1f}' => BreakKind::Punctuation,
        _ => BreakKind::None,
    }
}

/// The break after `grapheme`, given the text that follows it on the same line.
pub(super) fn break_after(grapheme: &str, rest: &str) -> BreakKind {
    if let Some(kind) = grapheme.chars().map(own_break).find(|kind| *kind != BreakKind::None) {
        return kind;
    }
    let (Some(first), Some(next)) = (grapheme.chars().next(), rest.chars().next()) else {
        return BreakKind::None;
    };
    match (script_of(first), script_of(next)) {
        (Script::Cjk, Script::Ascii) | (Script::Ascii, Script::Cjk) => BreakKind::Script,
        (Script::Cjk, Script::Cjk)
            if !matches!(next, '\u{3099}' | '\u{309a}' | '\u{30a0}' | '\u{30fb}') =>
        {
            BreakKind::Cjk
        }
        _ => BreakKind::None,
    }
}

/// Whether the text starts with a mark that stays with the word before it.
pub(super) fn is_closing_punctuation(rest: &str) -> bool {
    matches!(
        rest.chars().next(),
        Some(
            '.' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | ')'
                | ']'
                | '}'
                | '”'
                | '’'
                | '）'
                | '］'
                | '｝'
                | '」'
                | '』'
                | '】'
                | '》'
                | '〉'
                | '\u{3001}'
                | '\u{3002}'
                | '\u{ff01}'
                | '\u{ff0c}'
                | '\u{ff1a}'
                | '\u{ff1f}'
        )
    )
}

/// The word boundaries of the line `from..to`: for each, where the breaking grapheme starts
/// and ends.
fn boundaries(text: &str, from: usize, to: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    text[from..to].grapheme_indices(true).filter_map(move |(offset, grapheme)| {
        let end = from + offset + grapheme.len();
        match break_after(grapheme, &text[end..to]) {
            BreakKind::None | BreakKind::Cjk => None,
            _ => Some((from + offset, end)),
        }
    })
}

/// The next word boundary after `position`, else the start of the next line.
pub(super) fn word_forward(text: &str, position: usize) -> usize {
    let start = super::text::line_start(text, position);
    let end = super::text::line_end(text, position);
    let is_word =
        |at: usize| text[at..].chars().next().is_some_and(|c| script_of(c) != Script::Other);
    boundaries(text, start, end)
        .find(|&(at, after)| after > position && (at > position || (at == position && is_word(at))))
        .map(|(_, after)| after)
        .unwrap_or(if end < text.len() { end + 1 } else { end })
}

/// The last word boundary before `position`, else the end of the line above.
pub(super) fn word_backward(text: &str, position: usize) -> usize {
    let start = super::text::line_start(text, position);
    let end = super::text::line_end(text, position);
    boundaries(text, start, end)
        .map(|(_, after)| after)
        .take_while(|&after| after < position)
        .last()
        .unwrap_or(start.saturating_sub(1))
}
