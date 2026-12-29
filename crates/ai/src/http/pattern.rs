//! A small matcher for the phrase patterns provider error text is classified with.
//!
//! It covers the regular-expression features those patterns use: case-insensitive literals,
//! optional and alternative groups, runs of a character class, `.{0,n}`, `\b`, and the
//! lookarounds of two expressions. Every pattern is a fixed token list, so the search is
//! a backtracking walk without allocation.

/// The character classes the patterns name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Set {
    /// `\d`
    Digit,
    /// `[\d,]`
    DigitComma,
    /// `[\d.]`
    DigitDot,
    /// `\s`
    Space,
    /// `[-_\s]`
    Gap,
    /// `[_\s]`
    Under,
    /// `\W`
    NonWord,
}

/// No upper bound on a run.
pub(crate) const MANY: usize = usize::MAX;

/// One piece of a pattern.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Token {
    /// `^`
    Start,
    /// A literal, matched without regard to ASCII case.
    Lit(&'static str),
    /// Alternatives, each a sequence; an empty alternative makes the group optional.
    Group(&'static [&'static [Token]]),
    /// From `min` to `max` bytes of one class.
    Run { set: Set, min: usize, max: usize },
    /// `.{0,max}`: any bytes but line breaks.
    Dots { max: usize },
    /// `\b`
    Boundary,
    /// `(?!\s*(?:words))`: none of the words follows the spaces here.
    NotAhead(&'static [&'static str]),
    /// `(?<!words)`: the text before here does not end with one of the words.
    NotBehind(&'static [&'static str]),
}

/// Whether any of the patterns is found in `text`.
pub(crate) fn any_found(patterns: &[&[Token]], text: &str) -> bool {
    patterns.iter().any(|tokens| found(tokens, text.as_bytes()))
}

/// Whether the pattern matches at some place in `text`.
fn found(tokens: &[Token], text: &[u8]) -> bool {
    (0..=text.len()).any(|start| run(tokens, text, start, &mut |_| true))
}

/// The continuation: called with the place a match of the tokens so far ends.
type Done<'a> = &'a mut dyn FnMut(usize) -> bool;

fn run(tokens: &[Token], text: &[u8], pos: usize, done: Done<'_>) -> bool {
    let Some((first, rest)) = tokens.split_first() else {
        return done(pos);
    };
    match *first {
        Token::Start => pos == 0 && run(rest, text, pos, done),
        Token::Lit(word) => {
            starts_with_ci(text, pos, word.as_bytes()) && run(rest, text, pos + word.len(), done)
        }
        Token::Group(alternatives) => run_group(alternatives, rest, text, pos, done),
        Token::Run { set, min, max } => {
            let end = scan(text, pos, max, |byte| in_set(set, byte));
            run_lengths(rest, text, pos + min, end, done)
        }
        Token::Dots { max } => {
            let end = scan(text, pos, max, |byte| byte != b'\n' && byte != b'\r');
            run_lengths(rest, text, pos, end, done)
        }
        Token::Boundary => is_boundary(text, pos) && run(rest, text, pos, done),
        Token::NotAhead(words) => {
            let after = skip_spaces(text, pos);
            !words.iter().any(|word| starts_with_ci(text, after, word.as_bytes()))
                && run(rest, text, pos, done)
        }
        Token::NotBehind(words) => {
            let before = &text[..pos];
            !words.iter().any(|word| ends_with_ci(before, word.as_bytes()))
                && run(rest, text, pos, done)
        }
    }
}

/// Tries each alternative, then the tokens after the group.
fn run_group(
    alternatives: &[&[Token]],
    rest: &[Token],
    text: &[u8],
    pos: usize,
    done: Done<'_>,
) -> bool {
    for alternative in alternatives {
        let matched = run(alternative, text, pos, &mut |end| run(rest, text, end, &mut *done));
        if matched {
            return true;
        }
    }
    false
}

/// Tries every length from the longest to the shortest, from `first` to `last`.
fn run_lengths(rest: &[Token], text: &[u8], first: usize, last: usize, done: Done<'_>) -> bool {
    (first..=last).rev().any(|end| run(rest, text, end, &mut *done))
}

/// The place after the longest run of bytes that pass `keep`, at most `max` of them.
fn scan(text: &[u8], pos: usize, max: usize, keep: impl Fn(u8) -> bool) -> usize {
    let limit = pos.saturating_add(max).min(text.len());
    let mut end = pos;
    while end < limit && keep(text[end]) {
        end += 1;
    }
    end
}

fn in_set(set: Set, byte: u8) -> bool {
    match set {
        Set::Digit => byte.is_ascii_digit(),
        Set::DigitComma => byte.is_ascii_digit() || byte == b',',
        Set::DigitDot => byte.is_ascii_digit() || byte == b'.',
        Set::Space => is_space(byte),
        Set::Gap => byte == b'-' || byte == b'_' || is_space(byte),
        Set::Under => byte == b'_' || is_space(byte),
        Set::NonWord => !is_word(byte),
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_boundary(text: &[u8], pos: usize) -> bool {
    let before = pos > 0 && is_word(text[pos - 1]);
    let after = pos < text.len() && is_word(text[pos]);
    before != after
}

fn skip_spaces(text: &[u8], pos: usize) -> usize {
    scan(text, pos, MANY, is_space)
}

fn starts_with_ci(text: &[u8], pos: usize, word: &[u8]) -> bool {
    text.get(pos..pos + word.len()).is_some_and(|slice| slice.eq_ignore_ascii_case(word))
}

fn ends_with_ci(before: &[u8], word: &[u8]) -> bool {
    before.len() >= word.len() && before[before.len() - word.len()..].eq_ignore_ascii_case(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGITS: &[Token] =
        &[Token::Lit("limit "), Token::Run { set: Set::Digit, min: 1, max: MANY }];

    #[test]
    fn matches_literals_without_case() {
        assert!(found(&[Token::Lit("Too Many")], b"a TOO many b"));
        assert!(!found(&[Token::Lit("too many")], b"too  many"));
    }

    #[test]
    fn matches_runs_and_groups() {
        assert!(found(DIGITS, b"the limit 42"));
        assert!(!found(DIGITS, b"the limit of x"));
        let alternatives: &[&[Token]] = &[&[Token::Lit("cat")], &[Token::Lit("dog")]];
        assert!(found(&[Token::Group(alternatives), Token::Lit("s")], b"dogs"));
    }

    #[test]
    fn checks_boundaries_and_lookarounds() {
        assert!(found(&[Token::Boundary, Token::Lit("cat"), Token::Boundary], b"a cat."));
        assert!(!found(&[Token::Boundary, Token::Lit("cat"), Token::Boundary], b"concat"));
        assert!(!found(&[Token::Lit("images"), Token::NotAhead(&["page"])], b"images pages"));
        assert!(found(&[Token::Lit("images"), Token::NotAhead(&["page"])], b"images tall"));
        assert!(!found(&[Token::NotBehind(&["token_"]), Token::Lit("quota")], b"token_quota"));
    }

    #[test]
    fn dots_stop_at_line_breaks() {
        let tokens = [Token::Lit("a"), Token::Dots { max: MANY }, Token::Lit("z")];
        assert!(found(&tokens, b"a-------z"));
        assert!(!found(&tokens, b"a--\n--z"));
    }

    #[test]
    fn start_anchor_only_matches_the_beginning() {
        assert!(found(&[Token::Start, Token::Lit("abc")], b"abc"));
        assert!(!found(&[Token::Start, Token::Lit("abc")], b"x abc"));
    }
}
