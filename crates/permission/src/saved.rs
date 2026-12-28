//! Which patterns an "Allow always" answer may save.
//!
//! A saved pattern that matches far more than the one call shown is refused: a shell pattern of only wildcards, or one
//! that lets a shell, an interpreter, a privilege wrapper or the session CLI run any command, and for external
//! directories the whole filesystem, a drive or the home directory. The call itself is still allowed once.
//!
//! The home directory is passed in, so the check does not depend on the computer it runs on.

use std::sync::OnceLock;

use regex::Regex;

use crate::js;

const WRAPPERS: [&str; 11] = [
    "nohup", "xargs", "timeout", "setsid", "exec", "command", "stdbuf", "unbuffer", "nice",
    "ionice", "time",
];
const TIMING: [&str; 3] = ["nice", "ionice", "time"];

/// True when `pattern` is too broad to save for `action`.
pub fn broad(action: &str, pattern: &str, home: &str) -> bool {
    match action {
        "shell" => broad_shell(pattern),
        "external_directory" => broad_directory(pattern, home),
        _ => false,
    }
}

/// The patterns of `save` that may be remembered for `action`, in their order.
pub fn narrow<'a>(action: &str, save: &[&'a str], home: &str) -> Vec<&'a str> {
    save.iter().copied().filter(|pattern| !broad(action, pattern, home)).collect()
}

// `*`, `?` and runs of them, as a whole word.
fn wildcard_only(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c == '*' || c == '?')
}

fn broad_shell(pattern: &str) -> bool {
    let words = js::split_space(js::trim(pattern));
    if words.iter().all(|word| wildcard_only(word)) {
        return true;
    }
    broad_command(&words)
}

// The program name of a word: the last path segment, without `.exe`, in lower case. A segment break is a slash or a
// backslash on the same line, as `.*` in the TypeScript does not cross a line terminator.
fn command_name(word: &str) -> String {
    let base = strip_to_last_separator(word);
    let without_exe = match base.len().checked_sub(4) {
        Some(split)
            if base.is_char_boundary(split) && base[split..].eq_ignore_ascii_case(".exe") =>
        {
            &base[..split]
        }
        _ => base,
    };
    without_exe.to_lowercase()
}

fn strip_to_last_separator(word: &str) -> &str {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    let pattern =
        PATTERN.get_or_init(|| Regex::new(&format!("^{}*[\\\\/]", js::DOT)).ok()).as_ref();
    match pattern.and_then(|regex| regex.find(word)) {
        Some(found) => &word[found.end()..],
        None => word,
    }
}

// Options, `NAME=value` assignments and, for wrappers, counts such as `timeout 5` come before the command they run.
fn leading_option(word: &str) -> bool {
    word.starts_with('-') || is_slash_letter(word) || is_assignment(word)
}

fn leading_wrapper_argument(word: &str) -> bool {
    leading_option(word) || is_count(word)
}

fn is_slash_letter(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() == 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic()
}

// `NAME=` where NAME is an ASCII identifier, as `/^[A-Za-z_]\w*=/`.
fn is_assignment(word: &str) -> bool {
    let bytes = word.as_bytes();
    let Some((first, rest)) = bytes.split_first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || *first == b'_') {
        return false;
    }
    match rest.iter().position(|b| *b == b'=') {
        Some(index) => rest[..index].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_'),
        None => false,
    }
}

// A count such as `5`, `10s` or `1.5m`.
fn is_count(word: &str) -> bool {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| Regex::new("^[0-9.]+[smhd]?$").ok())
        .as_ref()
        .is_some_and(|regex| regex.is_match(word))
}

fn skip_while<'a>(words: &'a [&'a str], skip: fn(&str) -> bool) -> &'a [&'a str] {
    let index = words.iter().position(|word| !skip(word)).unwrap_or(words.len());
    &words[index..]
}

// Shells, interpreters, privilege wrappers and the session CLI. A wildcard for the program they run allows any command.
fn runs_commands(name: &str) -> bool {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| {
            Regex::new(
                "^(?:sh|bash|zsh|dash|ksh|fish|pwsh|powershell|cmd|eval|env|sudo|doas|su|yukioshi|opencode|npx|bunx|pnpx|uvx|bun|deno|(?:python|pypy|perl|ruby|php|node|nodejs|lua)[0-9.]*)$",
            )
            .ok()
        })
        .as_ref()
        .is_some_and(|regex| regex.is_match(&js::ascii_lower(name)))
}

/// True when the command the words start with is a broad save: a wildcard for what it runs, directly or through a wrapper.
fn broad_command(words: &[&str]) -> bool {
    let Some((first, rest)) = words.split_first() else {
        return false;
    };
    let head = command_name(first);
    if WRAPPERS.contains(&head.as_str()) {
        let inner = skip_while(rest, leading_wrapper_argument);
        if inner.is_empty() {
            return false;
        }
        if inner.iter().all(|word| wildcard_only(word)) {
            return !TIMING.contains(&head.as_str());
        }
        return broad_command(inner);
    }
    if !runs_commands(&head) {
        return false;
    }
    // Options may come first (`sh -c *`); the operand after them is the program or script that runs.
    let inner = skip_while(rest, leading_option);
    let Some(operand) = inner.first() else {
        return false;
    };
    operand.contains(['*', '?']) || broad_command(inner)
}

fn broad_directory(pattern: &str, home: &str) -> bool {
    if wildcard_only(pattern) {
        return true;
    }
    // `/*`, `/`, `C:\*`, `~/*` and the home directory itself, with or without the trailing `/*`.
    let base = trim_trailing_separators(strip_star_segment(pattern));
    if base.is_empty() || is_drive(base) || base == "~" {
        return true;
    }
    let home = trim_trailing_separators(home);
    !home.is_empty() && base == home
}

fn strip_star_segment(pattern: &str) -> &str {
    for suffix in ["/*", "\\*"] {
        if let Some(rest) = pattern.strip_suffix(suffix) {
            return rest;
        }
    }
    pattern
}

fn trim_trailing_separators(text: &str) -> &str {
    text.trim_end_matches(['/', '\\'])
}

fn is_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}
