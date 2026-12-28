//! Word handling shared by the search and the task layer: splitting, stop words,
//! light stemming and one-letter differences. Both sides of a match use the same rules.

/// Words that carry no meaning for a search. Generic verbs are here too, so that
/// "turn off the sandbox" is judged by "sandbox" alone.
const STOPWORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "to",
    "of",
    "in",
    "on",
    "for",
    "with",
    "how",
    "do",
    "i",
    "is",
    "it",
    "my",
    "me",
    "can",
    "what",
    "which",
    "and",
    "or",
    "from",
    "that",
    "this",
    "be",
    "by",
    "let",
    "without",
    "please",
    "need",
    "want",
    "get",
    "does",
    "where",
    "much",
    "each",
    "time",
    "make",
    "use",
    "way",
    "there",
    "some",
    "your",
    "our",
    "turn",
    "off",
    "set",
    "sets",
    "change",
    "give",
    "tell",
    "show",
    "shows",
    "many",
    "used",
    "under",
    "into",
    "about",
    "have",
    "has",
    "am",
    "are",
    "was",
    "were",
    "if",
    "so",
    "at",
    "as",
    "also",
    "did",
    "happen",
    "happens",
    "now",
    "right",
    "currently",
    "still",
    "just",
];

/// The words of a text, lower-cased, stemmed, and without stop words.
pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    words_raw(text).filter(|word| !STOPWORDS.contains(&word.as_str())).map(|word| stem(&word))
}

/// The words of a text, lower-cased and without stemming.
pub fn words_raw(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;:!?=|+".contains(c))
        .map(|word| word.trim_matches('.').to_lowercase())
        .filter(|word| !word.is_empty())
}

/// Drops the common endings of English words, so that "edits", "asking" and "agents" match
/// "edit", "ask" and "agent". Words are stemmed the same way on both sides of a search.
pub fn stem(word: &str) -> String {
    let len = word.chars().count();
    if len > 5 && word.ends_with("ing") {
        return undouble(&word[..word.len() - 3]).to_string();
    }
    if len > 4 && word.ends_with("ed") && !word.ends_with("eed") {
        return undouble(&word[..word.len() - 2]).to_string();
    }
    if len > 3 && word.ends_with('s') && !word.ends_with("ss") {
        return word[..word.len() - 1].to_string();
    }
    word.to_string()
}

/// "runn" becomes "run", but "call" and "stop" keep their letters where the doubling is real.
fn undouble(base: &str) -> &str {
    let bytes = base.as_bytes();
    let n = bytes.len();
    if n > 2 && bytes[n - 1] == bytes[n - 2] && !b"aeiouls".contains(&bytes[n - 1]) {
        &base[..n - 1]
    } else {
        base
    }
}

/// True when the two words differ by one inserted, removed or changed letter.
pub fn within_one_edit(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a == b || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (mut i, mut j, mut edits) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Greater => i += 1,
            std::cmp::Ordering::Less => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    edits + (a.len() - i) + (b.len() - j) <= 1
}
