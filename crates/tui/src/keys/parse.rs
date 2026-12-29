//! Parses binding strings such as `ctrl+c,<leader>q` into key sequences. Follows the
//! TypeScript parser of @opentui/keymap: a comma separates bindings, `<leader>` is the
//! leader token, and a bad or unknown piece is dropped with an issue instead of failing
//! the whole config.

use super::named::NAMED_KEYS;
use super::stroke::{KeyName, Mods, Part, Stroke};

/// One binding of a comma-separated key string, with its text after aliases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub raw: String,
    pub parts: Vec<Part>,
}

/// The result of parsing one key string.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub pieces: Vec<Piece>,
    pub issues: Vec<String>,
}

/// Parses a key string. `leader` is the key the `<leader>` token stands for; without a
/// valid leader the token is unknown and its binding is dropped.
pub fn parse_binding_key(input: &str, leader: Option<&str>) -> Parsed {
    parse_with_leader(input, leader.and_then(parse_single_stroke))
}

/// Parses a key string when the leader is already known as a stroke.
pub(crate) fn parse_with_leader(input: &str, leader: Option<Stroke>) -> Parsed {
    let mut parsed = Parsed::default();
    let texts: Vec<String> = if input.contains(',') {
        let pieces: Vec<&str> = input.split(',').map(str::trim).collect();
        if pieces.iter().any(|piece| piece.is_empty()) {
            parsed.issues.push(format!(
                "Invalid key sequence \"{input}\": comma-separated bindings cannot contain empty entries"
            ));
            return parsed;
        }
        pieces.into_iter().map(str::to_owned).collect()
    } else {
        vec![input.to_owned()]
    };
    for raw in texts {
        let text = replace_aliases(&raw);
        match parse_sequence(&text, leader.as_ref()) {
            Ok(Some(parts)) if parsed.pieces.iter().any(|kept| clashes(&kept.parts, &parts)) => {
                parsed.issues.push(CLASH_ISSUE.to_owned());
            }
            Ok(Some(parts)) => parsed.pieces.push(Piece { raw: text, parts }),
            Ok(None) => {}
            Err(issue) => parsed.issues.push(issue),
        }
    }
    parsed
}

/// The message for a binding dropped by the clash rule.
pub(crate) const CLASH_ISSUE: &str = "Keymap bindings cannot use the same sequence as both an exact match and a prefix in the same layer";

/// Two press sequences clash when one is a strict prefix of the other: one cannot both
/// run and wait for more keys in the same layer.
pub(crate) fn clashes(left: &[Part], right: &[Part]) -> bool {
    is_strict_prefix(left, right) || is_strict_prefix(right, left)
}

fn is_strict_prefix(short: &[Part], long: &[Part]) -> bool {
    short.len() < long.len() && short.iter().zip(long).all(|(a, b)| a.stroke == b.stroke)
}

/// The leader key must be exactly one stroke; a longer key is not a token.
pub(crate) fn parse_single_stroke(text: &str) -> Option<Stroke> {
    match parse_sequence(text, None) {
        Ok(Some(parts)) if parts.len() == 1 => parts.into_iter().next().map(|part| part.stroke),
        _ => None,
    }
}

/// Aliases the config may use for key names. Applied to each comma piece.
const ALIASES: [(&str, &str); 4] =
    [("enter", "return"), ("esc", "escape"), ("pgdown", "pagedown"), ("pgup", "pageup")];

fn replace_aliases(text: &str) -> String {
    ALIASES.iter().fold(text.to_owned(), |acc, (from, to)| replace_alias(&acc, from, to))
}

/// Replaces a whole key name, matched without case, when it stands at a key boundary.
fn replace_alias(text: &str, from: &str, to: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let width = from.chars().count();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let starts_here = index == 0 || is_alias_before(chars[index - 1]);
        let ends_here = chars.get(index + width).is_none_or(|&c| is_alias_after(c));
        if starts_here && ends_here && starts_with_ascii_ci(&chars, index, from) {
            out.push_str(to);
            index += width;
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn is_alias_before(c: char) -> bool {
    matches!(c, '+' | ',' | '>') || c.is_whitespace()
}

fn is_alias_after(c: char) -> bool {
    matches!(c, '+' | ',' | '<') || c.is_whitespace()
}

/// What one step of the parser produced.
enum Step {
    /// A token the parser does not know: the whole piece is dropped.
    Unknown,
    Part(Part, usize),
}

/// Parses one piece. `Ok(None)` means the piece holds an unknown token.
fn parse_sequence(text: &str, leader: Option<&Stroke>) -> Result<Option<Vec<Part>>, String> {
    if text.is_empty() {
        return Err("Invalid key sequence: sequence cannot be empty".to_owned());
    }
    let chars: Vec<char> = text.chars().collect();
    if text.contains('+') && text.chars().any(char::is_whitespace) {
        return parse_string_key(text).map(|stroke| Some(vec![Part::key(stroke)]));
    }
    let mut parts = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        match parse_step(&chars, index, leader)? {
            Step::Unknown => return Ok(None),
            Step::Part(part, next) => {
                parts.push(part);
                index = next;
            }
        }
    }
    Ok(Some(parts))
}

fn parse_step(chars: &[char], index: usize, leader: Option<&Stroke>) -> Result<Step, String> {
    match chars[index] {
        '<' => {
            if let Some(end) = find_char(chars, index + 1, '>') {
                let token = normalize_token(&chars[index + 1..end])?;
                return Ok(match (token.as_str(), leader) {
                    ("leader", Some(stroke)) => {
                        Step::Part(Part { stroke: stroke.clone(), leader: true }, end + 1)
                    }
                    _ => Step::Unknown,
                });
            }
        }
        '{' => {
            if let Some(end) = find_char(chars, index + 1, '}') {
                normalize_token(&chars[index + 1..end])?;
                // No key patterns are registered, so every pattern is unknown.
                return Ok(Step::Unknown);
            }
        }
        _ => {}
    }
    if let Some((stroke, next)) = parse_modified(chars, index)? {
        return Ok(Step::Part(Part::key(stroke), next));
    }
    if let Some((name, length)) = find_named(chars, index) {
        let stroke = Stroke::new(KeyName::from_text(&name), Mods::default());
        return Ok(Step::Part(Part::key(stroke), index + length));
    }
    let name = chars[index].to_string();
    Ok(Step::Part(Part::key(Stroke::new(KeyName::from_text(&name), Mods::default())), index + 1))
}

fn find_char(chars: &[char], from: usize, wanted: char) -> Option<usize> {
    chars.get(from..)?.iter().position(|&c| c == wanted).map(|offset| from + offset)
}

fn normalize_token(inner: &[char]) -> Result<String, String> {
    let token: String = inner.iter().collect::<String>().trim().to_lowercase();
    if token.is_empty() {
        return Err("Invalid keymap token: token cannot be empty".to_owned());
    }
    Ok(token)
}

const MODIFIERS: [&str; 8] =
    ["control", "option", "shift", "super", "hyper", "ctrl", "meta", "alt"];

/// Reads `ctrl+shift+x` style strokes. `Ok(None)` when no modifier is at `index`.
fn parse_modified(chars: &[char], index: usize) -> Result<Option<(Stroke, usize)>, String> {
    let mut cursor = index;
    let mut mods = Mods::default();
    while cursor < chars.len() {
        let Some(modifier) = modifier_at(chars, cursor) else { break };
        let plus = cursor + modifier.len();
        if chars.get(plus) != Some(&'+') {
            break;
        }
        match modifier {
            "ctrl" | "control" => mods.ctrl = true,
            "shift" => mods.shift = true,
            "meta" | "alt" | "option" => mods.meta = true,
            "super" => mods.super_key = true,
            _ => mods.hyper = true,
        }
        cursor = plus + 1;
    }
    if cursor == index {
        return Ok(None);
    }
    let Some(&key) = chars.get(cursor) else {
        let rest: String = chars[index..].iter().collect();
        return Err(format!("Invalid key \"{rest}\": missing key name"));
    };
    let (name, length) = match find_named(chars, cursor) {
        Some(found) => found,
        None => (key.to_string(), 1),
    };
    Ok(Some((Stroke::new(KeyName::from_text(&name), mods), cursor + length)))
}

fn modifier_at(chars: &[char], index: usize) -> Option<&'static str> {
    MODIFIERS.into_iter().find(|modifier| starts_with_ascii_ci(chars, index, modifier))
}

/// The longest named key at `index`, or a function key such as `f12`.
fn find_named(chars: &[char], index: usize) -> Option<(String, usize)> {
    let longest = NAMED_KEYS
        .iter()
        .filter(|name| starts_with_ascii_ci(chars, index, name))
        .max_by_key(|name| name.len());
    if let Some(name) = longest {
        return Some(((*name).to_owned(), name.len()));
    }
    let is_f = chars.get(index).is_some_and(|c| c.eq_ignore_ascii_case(&'f'));
    let digit = |offset: usize| chars.get(index + offset).is_some_and(char::is_ascii_digit);
    if !is_f || !digit(1) {
        return None;
    }
    let end = if digit(2) { index + 3 } else { index + 2 };
    let text: String = chars[index..end.min(chars.len())].iter().collect();
    Some((text.to_lowercase(), end - index))
}

fn starts_with_ascii_ci(chars: &[char], index: usize, prefix: &str) -> bool {
    let mut position = index;
    for expected in prefix.chars() {
        match chars.get(position) {
            Some(found) if found.eq_ignore_ascii_case(&expected) => position += 1,
            _ => return false,
        }
    }
    true
}

/// Reads a stroke written as text, e.g. `shift + x` or `ctrl+alt+x`, with its modifiers.
fn parse_string_key(input: &str) -> Result<Stroke, String> {
    if input == " " {
        return Ok(Stroke::new(KeyName::from_text(" "), Mods::default()));
    }
    if input == "+" {
        return Ok(Stroke::new(KeyName::Char('+'), Mods::default()));
    }
    let mut mods = Mods::default();
    let mut name: Option<&str> = None;
    for raw in input.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => mods.ctrl = true,
            "shift" => mods.shift = true,
            "meta" | "alt" | "option" => mods.meta = true,
            "super" => mods.super_key = true,
            "hyper" => mods.hyper = true,
            _ => {
                if name.is_some() {
                    return Err(format!(
                        "Invalid key \"{input}\": multiple key names are not supported"
                    ));
                }
                name = Some(part);
            }
        }
    }
    match name {
        Some(name) => Ok(Stroke::new(KeyName::from_text(name), mods)),
        None => Err(format!("Invalid key \"{input}\": missing key name")),
    }
}
