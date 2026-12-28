//! The parts of JavaScript's string and number behaviour that the permission rules rely on.
//!
//! The rules were written against JavaScript, where `\s`, `.`, `toLowerCase`, `Number` and `JSON.stringify` differ from
//! Rust's own versions. A rule that means something different here could allow what the TypeScript denies, so each
//! helper follows the JavaScript definition exactly.

use serde_json::Value;

/// The characters JavaScript's `\s` matches: the white space and line terminator classes of ECMAScript.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// The line terminators, which `.` does not match in JavaScript.
pub fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The regular expression class for JavaScript's `.`: any character but a line terminator.
pub const DOT: &str = "[^\\n\\r\\x{2028}\\x{2029}]";

/// The regular expression class for JavaScript's `\s`, with the same characters as [`is_space`].
pub const SPACE: &str = "[\\t\\n\\x{0B}\\x{0C}\\r \\x{a0}\\x{1680}\\x{2000}-\\x{200a}\\x{2028}\\x{2029}\\x{202f}\\x{205f}\\x{3000}\\x{feff}]";

/// `String.prototype.trim`, which removes the same characters as `\s`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `text.split(/\s+/)`: the pieces between runs of white space. An empty text gives one empty piece, as in JavaScript.
pub fn split_space(text: &str) -> Vec<&str> {
    let pieces: Vec<&str> = text.split(is_space).filter(|piece| !piece.is_empty()).collect();
    if pieces.is_empty() { vec![""] } else { pieces }
}

/// The length of a string in UTF-16 code units, which is what JavaScript counts.
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `Number.prototype.toString` for a finite or non-finite number, as JavaScript prints it.
pub fn number_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value < 0.0 {
        return format!("-{}", number_to_string(-value));
    }
    let scientific = format!("{value:e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let count = digits.len() as i32;
    let point = exponent + 1;
    if count <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - count) as usize))
    } else if 0 < point && point <= 21 {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{whole}.{fraction}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let e = point - 1;
        let sign = if e < 0 { "-" } else { "+" };
        let (first, rest) = digits.split_at(1);
        if rest.is_empty() {
            format!("{first}e{sign}{}", e.abs())
        } else {
            format!("{first}.{rest}e{sign}{}", e.abs())
        }
    }
}

/// `Number(text)` for the texts the rules meet: white space, decimal and `0x`/`0o`/`0b` integers. Anything else is
/// `None`, which the callers treat as not a number.
pub fn to_number(text: &str) -> Option<f64> {
    let trimmed = trim(text);
    if trimmed.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            if !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix)) {
                return u64::from_str_radix(digits, radix).ok().map(|value| value as f64);
            }
            return None;
        }
    }
    if trimmed.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) {
        return trimmed.parse::<f64>().ok();
    }
    None
}

/// `JSON.stringify` for a value parsed from JSON. Object keys keep their order, as they do in JavaScript.
pub fn json_stringify(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, &mut out);
    out
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => match number.as_f64() {
            Some(float) if float.is_finite() => out.push_str(&number_to_string(float)),
            _ => out.push_str("null"),
        },
        Value::String(text) => write_json_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `String(value)` for a JSON value that is not an object or an array.
pub fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => {
            number.as_f64().map_or_else(|| number.to_string(), number_to_string)
        }
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => json_stringify(value),
    }
}

/// The text of a string with the ASCII letters in lower case and everything else unchanged. A JavaScript pattern with
/// the `i` flag and no `u` flag matches ASCII letters only, so comparing against this text is the same match.
pub fn ascii_lower(text: &str) -> String {
    text.to_ascii_lowercase()
}

/// The code units of a string, which JavaScript compares one by one.
pub fn code_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
