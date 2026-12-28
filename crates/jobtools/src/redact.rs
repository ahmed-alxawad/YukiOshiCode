//! Masks secrets in text that an adapter copies into events and errors: the tail of a program's
//! stderr, a line it could not read, an unknown notification. Known token shapes, `name=value`
//! pairs whose name says secret, the value after `Bearer`, and private key blocks are masked. The
//! list is not complete: it stops the common leaks, and the store's masking covers what is saved.

const MASK: &str = "[redacted]";

/// Prefixes of well-known token formats. A word with one of them and more characters is a token.
const TOKEN_PREFIXES: [&str; 11] =
    ["sk-", "sk_", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "xox", "AKIA", "AIza", "glpat-"];

/// Names that mark the value after `=` or `:` as a secret, matched without case.
const SECRET_NAMES: [&str; 6] = ["token", "secret", "password", "passwd", "api_key", "apikey"];

/// Replaces the secrets in `text`. Line breaks and spacing stay as they were.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut open = Open::default();
    let mut in_key = false;
    for line in text.split_inclusive('\n') {
        if in_key {
            in_key = !line.contains("-----END");
            continue;
        }
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            out.push_str(MASK);
            out.push_str(line_break(line));
            in_key = !line.contains("-----END");
            continue;
        }
        out.push_str(&redact_line(line, &mut open));
    }
    out
}

fn line_break(line: &str) -> &str {
    if line.ends_with('\n') { "\n" } else { "" }
}

fn redact_line(line: &str, open: &mut Open) -> String {
    let mut out = String::with_capacity(line.len());
    for piece in line.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        let gap = &piece[word.len()..];
        if word.is_empty() {
            out.push_str(gap);
            continue;
        }
        let masked = redact_word(word, open);
        // A word that is gone with its quoted secret takes its space too.
        if !masked.is_empty() {
            out.push_str(&masked);
            out.push_str(gap);
        }
    }
    // A quote that does not close on its line is not carried to the next line.
    open.quote = None;
    out
}

fn redact_word(word: &str, open: &mut Open) -> String {
    if let Some(quote) = open.quote {
        // The rest of a quoted secret that began in an earlier word.
        return match word.find(quote) {
            Some(at) => {
                open.quote = None;
                word[at + quote.len_utf8()..].to_string()
            }
            None => String::new(),
        };
    }
    let (lead, core, tail) = split_wrap(word);
    if core.trim_matches([':', '=']).is_empty() {
        // Nothing to mask, but a `:` or `=` keeps a pending value pending.
        return word.to_string();
    }
    if open.value_next {
        open.value_next = false;
        return mask_value(word, open);
    }
    if is_token(core) {
        return format!("{lead}{MASK}{tail}");
    }
    if core.eq_ignore_ascii_case("bearer") {
        open.value_next = true;
        return word.to_string();
    }
    if let Some(at) = core.find(['=', ':']) {
        let name = core[..at].trim_matches(QUOTES).to_ascii_lowercase();
        if is_secret_name(&name) {
            // The value starts after the separator, and it may be quoted: `token="a b"`.
            let start = lead.len() + at + 1;
            let value = &word[start..];
            if value.is_empty() {
                open.value_next = true;
                return word.to_string();
            }
            return format!("{}{}", &word[..start], mask_value(value, open));
        }
    }
    word.to_string()
}

/// Quote marks around a value, and the brackets and separators that may stand next to it.
const WRAP_OPEN: [char; 7] = ['"', '\'', '`', '(', '[', '{', '<'];
const WRAP_CLOSE: [char; 9] = ['"', '\'', '`', ')', ']', '}', '>', ',', ';'];
const QUOTES: [char; 3] = ['"', '\'', '`'];

/// What the words before the current one leave open, so that the word that follows is masked.
#[derive(Default)]
struct Open {
    /// The next word is the value of a secret name, or of `Bearer`.
    value_next: bool,
    /// A masked value began with this quote and has not closed it yet.
    quote: Option<char>,
}

/// Splits a word into its leading wrap, its core and its trailing wrap: `("ghp_x")` gives `("`,
/// `ghp_x` and `")`.
fn split_wrap(word: &str) -> (&str, &str, &str) {
    let start = word.find(|c| !WRAP_OPEN.contains(&c)).unwrap_or(word.len());
    let rest = &word[start..];
    let end = rest
        .rfind(|c| !WRAP_CLOSE.contains(&c))
        .map_or(0, |at| at + rest[at..].chars().next().map_or(0, char::len_utf8));
    (&word[..start], &rest[..end], &rest[end..])
}

/// Masks a value that starts at `word`. A quoted value ends at its closing quote, which may be in
/// a later word: the quote is then kept open for the words after it.
fn mask_value(word: &str, open: &mut Open) -> String {
    if let Some(quote) = word.chars().next().filter(|c| QUOTES.contains(c)) {
        let inner = &word[quote.len_utf8()..];
        return match inner.find(quote) {
            // An empty quoted value has nothing to mask.
            Some(0) => word.to_string(),
            Some(at) => format!("{quote}{MASK}{}", &inner[at..]),
            None if inner.is_empty() => {
                // Only the opening quote: the value is in the next word.
                open.value_next = true;
                word.to_string()
            }
            None => {
                open.quote = Some(quote);
                format!("{quote}{MASK}")
            }
        };
    }
    let (lead, core, tail) = split_wrap(word);
    if core.is_empty() {
        open.value_next = true;
        return word.to_string();
    }
    format!("{lead}{MASK}{tail}")
}

fn is_secret_name(name: &str) -> bool {
    SECRET_NAMES.iter().any(|secret| name.contains(secret))
}

fn is_token(word: &str) -> bool {
    let known = TOKEN_PREFIXES
        .iter()
        .any(|prefix| word.starts_with(prefix) && word.len() >= prefix.len() + 8);
    let jwt = word.starts_with("eyJ") && word.matches('.').count() == 2;
    known || jwt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_and_its_spacing_stay() {
        let text = "error: tool failed at line 4\n\tnext  line";
        assert_eq!(redact(text), text);
        assert_eq!(redact(""), "");
    }

    #[test]
    fn token_shapes_are_masked() {
        assert_eq!(redact("key sk-abcdefghijk123 end"), "key [redacted] end");
        assert_eq!(redact("push ghp_abcdefghijklmnop"), "push [redacted]");
        assert_eq!(redact("jwt eyJhbGciOi.payload.sig"), "jwt [redacted]");
    }

    #[test]
    fn a_short_word_with_a_token_prefix_is_kept() {
        assert_eq!(redact("the sk-ok word"), "the sk-ok word");
    }

    #[test]
    fn values_of_secret_names_are_masked_and_the_name_stays() {
        assert_eq!(redact("API_KEY=abcd1234 ok"), "API_KEY=[redacted] ok");
        assert_eq!(redact("password:hunter2"), "password:[redacted]");
        assert_eq!(redact("path=/usr/bin"), "path=/usr/bin");
    }

    #[test]
    fn the_value_after_bearer_is_masked() {
        assert_eq!(
            redact("Authorization: Bearer abc123 done"),
            "Authorization: Bearer [redacted] done"
        );
    }

    #[test]
    fn a_private_key_block_is_masked_whole() {
        let text = "x\n-----BEGIN PRIVATE KEY-----\nMIIabc\n-----END PRIVATE KEY-----\nafter";
        assert_eq!(redact(text), "x\n[redacted]\nafter");
    }

    #[test]
    fn a_json_value_of_a_secret_name_is_masked_with_its_quotes() {
        assert_eq!(redact(r#""api_key": "plainvalue""#), r#""api_key": "[redacted]""#);
        assert_eq!(redact(r#"{"token":"abc123","n":1}"#), r#"{"token":"[redacted]","n":1}"#);
        assert_eq!(redact(r#""path": "/usr/bin""#), r#""path": "/usr/bin""#);
    }

    #[test]
    fn a_quoted_value_with_spaces_is_masked_to_its_closing_quote() {
        assert_eq!(redact("token='abc def' end"), "token='[redacted] end");
        assert_eq!(redact(r#"password="one two" ok"#), r#"password="[redacted] ok"#);
    }

    #[test]
    fn a_token_inside_quotes_or_brackets_is_masked() {
        assert_eq!(redact(r#"key "sk-abcdefghijk123" end"#), r#"key "[redacted]" end"#);
        assert_eq!(redact("push (ghp_abcdefghijklmnop)"), "push ([redacted])");
        assert_eq!(redact(r#"["sk-abcdefghijk123"]"#), r#"["[redacted]"]"#);
    }

    #[test]
    fn a_quoted_bearer_value_is_masked() {
        assert_eq!(
            redact(r#"Authorization: Bearer "abc123" done"#),
            r#"Authorization: Bearer "[redacted]" done"#
        );
    }

    #[test]
    fn a_private_key_block_cut_before_its_end_is_masked_to_the_end() {
        let text = "x\n-----BEGIN PRIVATE KEY-----\nMIIabc\nmore";
        assert_eq!(redact(text), "x\n[redacted]\n");
    }
}
