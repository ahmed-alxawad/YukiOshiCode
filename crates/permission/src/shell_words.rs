//! A reader of command text for the checks of what a command runs.
//!
//! Unlike a full shell scanner it never gives up. It reports the words, the redirects and the substitutions it can see,
//! also in commands that a scanner calls opaque, and it marks what is only known while the command runs. It works on
//! characters, which gives the same words as the TypeScript reader on UTF-16: the characters it treats specially are
//! all ASCII or white space, and other characters are copied as they are.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::js;

/// A word of a command, with quotes removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    /// The word without quotes, with `$HOME` and `$PWD` filled in.
    pub value: String,
    /// False when the shell fills part of the word in only while it runs.
    pub known: bool,
    /// The text of the word as written.
    pub source: String,
}

/// A redirect that names a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redirect {
    pub input: bool,
    pub target: Word,
}

/// One simple command: its words, its file redirects, and whether something arrives on its input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    pub stdin: bool,
}

/// The values a `$HOME` and a `$PWD` stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Variables<'a> {
    pub home: &'a str,
    pub cwd: &'a str,
}

/// Reads the simple commands of `source`, in order. Substitutions inside unquoted here-documents come after the
/// command that holds them, as they do in the TypeScript.
pub fn parse(source: &str, variables: Variables) -> Vec<Command> {
    let mut parser = Parser { chars: source.chars().collect(), variables, commands: Vec::new() };
    parser.list(0, None);
    parser.commands
}

/// What a redirect operator means for the word after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Input(bool),
    Heredoc,
    TabsHeredoc,
    HereString,
}

#[derive(Debug)]
struct Heredoc {
    delimiter: String,
    quoted: bool,
    tabs: bool,
}

struct Parser<'a> {
    chars: Vec<char>,
    variables: Variables<'a>,
    commands: Vec<Command>,
}

const OPERATORS: [&str; 10] = ["<<<", "<<-", "<<", "<>", "<&", ">&", ">>", ">|", ">", "<"];

impl Parser<'_> {
    fn at(&self, index: usize) -> Option<char> {
        self.chars.get(index).copied()
    }

    /// The text between two positions, clamped to the source.
    fn text(&self, from: usize, to: usize) -> String {
        let end = to.min(self.chars.len());
        if from >= end { String::new() } else { self.chars[from..end].iter().collect() }
    }

    fn list(&mut self, start: usize, end: Option<char>) -> usize {
        let mut at = start;
        let mut command = empty_command(false);
        let mut redirect: Option<Pending> = None;
        let mut heredocs: Vec<Heredoc> = Vec::new();
        while at < self.chars.len() {
            let ch = self.chars[at];
            if Some(ch) == end {
                self.finish(&mut command, &mut redirect, false);
                return at + 1;
            }
            if ch == ' ' || ch == '\t' || ch == '\r' {
                at += 1;
                continue;
            }
            if ch == '\\' && self.at(at + 1) == Some('\n') {
                at += 2;
                continue;
            }
            if ch == '#' {
                while self.at(at).is_some_and(|c| c != '\n') {
                    at += 1;
                }
                continue;
            }
            if ch == '\n' {
                self.finish(&mut command, &mut redirect, false);
                at += 1;
                for heredoc in heredocs.drain(..) {
                    at = self.body(at, &heredoc);
                }
                continue;
            }
            let is_process = (ch == '<' || ch == '>') && self.at(at + 1) == Some('(');
            if !is_process {
                if let Some(length) = self.operator_length(at) {
                    let kind = self
                        .text(at, at + length)
                        .trim_start_matches(|c: char| c.is_ascii_digit())
                        .to_string();
                    at += length;
                    if kind == "<<<" || kind.starts_with("<<") {
                        command.stdin = true;
                    }
                    redirect = Some(match kind.as_str() {
                        "<<<" => Pending::HereString,
                        "<<" => Pending::Heredoc,
                        "<<-" => Pending::TabsHeredoc,
                        _ => {
                            let input = kind.starts_with('<');
                            if input {
                                command.stdin = true;
                            }
                            Pending::Input(input)
                        }
                    });
                    continue;
                }
                if matches!(ch, ';' | '&' | '|' | '(' | ')') {
                    let next = self.at(at + 1);
                    let pipe = ch == '|' && next != Some('|');
                    self.finish(&mut command, &mut redirect, pipe);
                    at += if next == Some(ch) || (pipe && next == Some('&')) { 2 } else { 1 };
                    continue;
                }
            }
            let (word, next, quoted) = self.read(at);
            at = next;
            match redirect.take() {
                Some(Pending::Heredoc) => {
                    heredocs.push(Heredoc { delimiter: word.value, quoted, tabs: false })
                }
                Some(Pending::TabsHeredoc) => {
                    heredocs.push(Heredoc { delimiter: word.value, quoted, tabs: true })
                }
                Some(Pending::HereString) => {}
                Some(Pending::Input(input)) => {
                    // `2>&1` and `<&-` move descriptors rather than naming a file.
                    if !is_descriptor(&word.source) {
                        command.redirects.push(Redirect { input, target: word });
                    }
                }
                None => command.words.push(word),
            }
        }
        self.finish(&mut command, &mut redirect, false);
        at
    }

    fn finish(&mut self, command: &mut Command, redirect: &mut Option<Pending>, piped: bool) {
        let finished = std::mem::replace(command, empty_command(piped));
        if !finished.words.is_empty() || !finished.redirects.is_empty() {
            self.commands.push(finished);
        }
        *redirect = None;
    }

    // The length of the redirect operator at `at`, with any file-descriptor digits before it, or `None`.
    fn operator_length(&self, at: usize) -> Option<usize> {
        if self.at(at) == Some('&') && self.at(at + 1) == Some('>') {
            return Some(if self.at(at + 2) == Some('>') { 3 } else { 2 });
        }
        let mut index = at;
        while self.at(index).is_some_and(|c| c.is_ascii_digit()) {
            index += 1;
        }
        OPERATORS.iter().find_map(|operator| {
            let matches = operator
                .chars()
                .enumerate()
                .all(|(offset, op)| self.at(index + offset) == Some(op));
            matches.then(|| index + operator.len() - at)
        })
    }

    // Reads the commands of an unquoted here-document body and returns the position after its end line.
    fn body(&mut self, start: usize, heredoc: &Heredoc) -> usize {
        let mut at = start;
        while at < self.chars.len() {
            let stop = (at..self.chars.len())
                .find(|&index| self.chars[index] == '\n')
                .unwrap_or(self.chars.len());
            let line = self.text(at, stop);
            let compared = if heredoc.tabs { line.trim_start_matches('\t') } else { line.as_str() };
            if compared == heredoc.delimiter {
                return stop + 1;
            }
            if !heredoc.quoted {
                let nested = substitutions(&line);
                for text in nested {
                    let commands = parse(&text, self.variables);
                    self.commands.extend(commands);
                }
            }
            at = stop + 1;
        }
        at
    }

    fn read(&mut self, start: usize) -> (Word, usize, bool) {
        let mut at = start;
        let mut value = String::new();
        let mut known = true;
        let mut quoted = false;
        let mut double = false;
        while at < self.chars.len() {
            let ch = self.chars[at];
            if !double && (ch == '<' || ch == '>') && self.at(at + 1) == Some('(') {
                let next = self.list(at + 2, Some(')'));
                value.push_str(&self.text(at, next));
                known = false;
                at = next;
                continue;
            }
            if !double && is_word_break(ch) {
                break;
            }
            if ch == '\\' {
                let next = self.at(at + 1);
                quoted = true;
                if let Some(escaped) = next.filter(|c| *c != '\n') {
                    if double && !"$`\"\\".contains(escaped) {
                        value.push('\\');
                    }
                    value.push(escaped);
                }
                at += 2;
                continue;
            }
            if ch == '"' {
                double = !double;
                quoted = true;
                at += 1;
                continue;
            }
            if !double && ch == '\'' {
                let close = (at + 1..self.chars.len()).find(|&index| self.chars[index] == '\'');
                value.push_str(&self.text(at + 1, close.unwrap_or(self.chars.len())));
                quoted = true;
                at = close.map_or(self.chars.len(), |index| index + 1);
                continue;
            }
            if !double && ch == '$' && self.at(at + 1) == Some('\'') {
                quoted = true;
                at = self.ansi_c_quoted(at + 2, &mut value);
                continue;
            }
            if ch == '`' {
                let next = self.list(at + 1, Some('`'));
                value.push_str(&self.text(at, next));
                known = false;
                at = next;
                continue;
            }
            if ch == '$' && self.at(at + 1) == Some('(') {
                let next = self.list(at + 2, Some(')'));
                value.push_str(&self.text(at, next));
                known = false;
                at = next;
                continue;
            }
            if ch == '$' {
                if let Some((name, length)) = variable_at(&self.chars, at) {
                    value.push_str(if name == "HOME" {
                        self.variables.home
                    } else {
                        self.variables.cwd
                    });
                    at += length;
                    continue;
                }
                if self.at(at + 1).is_some_and(is_unknown_expansion_start) {
                    known = false;
                }
            }
            value.push(ch);
            at += 1;
        }
        if at == start {
            at += 1;
        }
        let word = Word { value, known, source: self.text(start, at) };
        (word, at, quoted)
    }

    // Reads the body of a `$'...'` word from `at` to its closing quote, and returns the position after it.
    fn ansi_c_quoted(&self, start: usize, value: &mut String) -> usize {
        let mut at = start;
        while at < self.chars.len() && self.chars[at] != '\'' {
            if self.chars[at] != '\\' {
                value.push(self.chars[at]);
                at += 1;
                continue;
            }
            if let Some((decoded, length)) = escape_code(&self.chars, at) {
                value.push(decoded);
                at += length;
                continue;
            }
            at += 1;
            match self.at(at) {
                Some(escaped) => value.push_str(&ansi_escape(escaped)),
                None => value.push_str("\\undefined"),
            }
            at += 1;
        }
        at + 1
    }
}

fn empty_command(stdin: bool) -> Command {
    Command { words: Vec::new(), redirects: Vec::new(), stdin }
}

fn is_word_break(ch: char) -> bool {
    js::is_space(ch) || matches!(ch, ';' | '&' | '|' | '<' | '>' | '(' | ')')
}

fn is_unknown_expansion_start(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '@' | '*' | '#' | '?' | '!' | '{' | '-')
}

fn is_descriptor(source: &str) -> bool {
    source == "-" || (!source.is_empty() && source.bytes().all(|b| b.is_ascii_digit()))
}

// `$HOME` or `$PWD`, with or without braces, when it is not the start of a longer name.
fn variable_at(chars: &[char], at: usize) -> Option<(&'static str, usize)> {
    for name in ["HOME", "PWD"] {
        if matches_at(chars, at + 2, name)
            && chars.get(at + 2 + name.len()) == Some(&'}')
            && chars.get(at + 1) == Some(&'{')
        {
            return Some((name, name.len() + 3));
        }
    }
    for name in ["HOME", "PWD"] {
        if matches_at(chars, at + 1, name)
            && !chars.get(at + 1 + name.len()).is_some_and(|c| is_identifier_char(*c))
        {
            return Some((name, name.len() + 1));
        }
    }
    None
}

fn is_identifier_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn matches_at(chars: &[char], at: usize, text: &str) -> bool {
    text.chars().enumerate().all(|(offset, expected)| chars.get(at + offset) == Some(&expected))
}

// The escape `\xHH`, `\x H` or `\NNN` at `at`, with the character it stands for and the length it takes.
fn escape_code(chars: &[char], at: usize) -> Option<(char, usize)> {
    if chars.get(at + 1) == Some(&'x') {
        let digits = count_while(chars, at + 2, 2, |c| c.is_ascii_hexdigit());
        if digits > 0 {
            let text: String = chars[at + 2..at + 2 + digits].iter().collect();
            let code = u32::from_str_radix(&text, 16).ok()?;
            return Some((char::from_u32(code)?, 2 + digits));
        }
    }
    let digits = count_while(chars, at + 1, 3, |c| ('0'..='7').contains(&c));
    if digits == 0 {
        return None;
    }
    let text: String = chars[at + 1..at + 1 + digits].iter().collect();
    let code = u32::from_str_radix(&text, 8).ok()?;
    Some((char::from_u32(code)?, 1 + digits))
}

fn count_while(chars: &[char], from: usize, limit: usize, accept: impl Fn(char) -> bool) -> usize {
    (0..limit).take_while(|offset| chars.get(from + offset).is_some_and(|c| accept(*c))).count()
}

// What `\c` means inside `$'...'` for the escapes it knows; any other character after a backslash is kept with it.
fn ansi_escape(escaped: char) -> String {
    match escaped {
        'n' => "\n".to_string(),
        't' => "\t".to_string(),
        'r' => "\r".to_string(),
        '\\' => "\\".to_string(),
        '\'' => "'".to_string(),
        '"' => "\"".to_string(),
        other => format!("\\{other}"),
    }
}

// The text of each `$(...)` or backtick substitution in a line, without its delimiters.
fn substitutions(line: &str) -> Vec<String> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(pattern) =
        PATTERN.get_or_init(|| Regex::new(r"\$\(([^()]*)\)|`([^`]*)`").ok()).as_ref()
    else {
        return Vec::new();
    };
    pattern
        .captures_iter(line)
        .filter_map(|captures| {
            captures.get(1).or_else(|| captures.get(2)).map(|found| found.as_str().to_string())
        })
        .collect()
}
