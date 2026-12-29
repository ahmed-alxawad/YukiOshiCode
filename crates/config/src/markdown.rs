//! Front matter of Markdown agent and command files. Only YAML is read: a JavaScript front matter would run code
//! before any trust check. Lines that other coding agents write loosely (unquoted colons, leading `[Tag]`) are
//! repaired by retrying those values as block scalars.

use serde_json::{Map, Value};

use crate::error::ConfigError;
use crate::yaml;

const REFUSED: &str = "Only YAML front matter is supported; JavaScript front matter is refused";

/// A parsed file: its front matter as an object, and the body after it.
#[derive(Debug, Clone, PartialEq)]
pub struct Markdown {
    pub data: Map<String, Value>,
    pub content: String,
}

/// Parses front matter, retrying once with the repaired text when the YAML is loose.
pub fn parse(content: &str) -> Result<Markdown, ConfigError> {
    read_with_repairs(content, parse_strict)
}

/// Reads the text as written first. When that fails, reads the sanitized text, then the sanitized text with flow
/// continuation lines indented. The first attempt that reads wins; the last error is returned when none does.
fn read_with_repairs<T>(
    content: &str,
    read: impl Fn(&str) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    if let Ok(value) = read(content) {
        return Ok(value);
    }
    let repaired = sanitize(content);
    match read(&repaired) {
        Ok(value) => Ok(value),
        Err(_) => read(&indent_flow_continuations(&repaired)),
    }
}

/// Indents every line that continues a flow collection or a multi-line quoted value by two spaces. js-yaml accepts any
/// indentation there, while the YAML reader needs continuation lines deeper than their key. The added spaces do not
/// change the value, because a folded line loses its leading spaces anyway.
fn indent_flow_continuations(content: &str) -> String {
    let Some((start, end)) = frontmatter_span(content) else {
        return content.to_string();
    };
    let mut flow: Option<FlowState> = None;
    let mut quote: Option<char> = None;
    let mut lines: Vec<String> = Vec::new();
    for line in js_lines(&content[start..end]) {
        if let Some(state) = flow.take() {
            flow = scan_flow(line, state).state;
            lines.push(format!("  {line}"));
            continue;
        }
        if let Some(open) = quote {
            quote = scan_quote(line, Some(open));
            lines.push(format!("  {line}"));
            continue;
        }
        if let Some((_, raw_value)) = split_entry(line) {
            let value = raw_value.trim();
            if value.starts_with('[') || value.starts_with('{') {
                let scan = scan_flow(value, FlowState::default());
                if scan.status == FlowStatus::Open {
                    flow = scan.state;
                }
            } else if let Some(open) = value.chars().next().filter(|c| *c == '"' || *c == '\'') {
                quote = scan_quote(&value[open.len_utf8()..], Some(open));
            }
        }
        lines.push(line.to_string());
    }
    format!("{}{}{}", &content[..start], lines.join("\n"), &content[end..])
}

/// Follows a quoted scalar across lines. `open` is the quote that is still open at the start of `text`; the result
/// is the quote still open at its end, or None once the scalar closes. A doubled single quote and a backslash in
/// double quotes are escapes.
fn scan_quote(text: &str, open: Option<char>) -> Option<char> {
    let state = open?;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (state, ch) {
            ('"', '\\') => {
                chars.next();
            }
            ('"', '"') => return None,
            ('\'', '\'') => {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    return None;
                }
            }
            _ => {}
        }
    }
    Some(state)
}

/// Like `parse`, but returns None instead of an error.
pub fn parse_option(content: &str) -> Option<Markdown> {
    parse(content).ok()
}

/// The front matter as the YAML reader gives it, before the check that it is a mapping. With repairs applied, the
/// same as `parse`, and used by the golden tests to compare every YAML document with js-yaml.
pub fn front_matter_value(content: &str) -> Result<Value, ConfigError> {
    read_with_repairs(content, |text| match split_front_matter(text)? {
        Some((front, _)) => yaml_to_value(front),
        None => Ok(Value::Null),
    })
}

fn parse_strict(content: &str) -> Result<Markdown, ConfigError> {
    let Some((front, body)) = split_front_matter(content)? else {
        return Ok(Markdown { data: Map::new(), content: content.to_string() });
    };
    let data = match yaml_to_value(front)? {
        Value::Null => Map::new(),
        Value::Object(object) => object,
        _ => return Err(ConfigError::FrontMatter("front matter is not a mapping".into())),
    };
    Ok(Markdown { data, content: body.to_string() })
}

/// Splits `---` front matter from the body. A `---js` or `---javascript` opener is refused, never read. The closing
/// line is the first `\n---`, as in gray-matter; text without an opener or a closer is body only.
fn split_front_matter(content: &str) -> Result<Option<(&str, &str)>, ConfigError> {
    let Some(after_open) = content.strip_prefix("---") else {
        return Ok(None);
    };
    let Some(newline) = after_open.find('\n') else {
        return Ok(None);
    };
    let language = after_open[..newline].trim();
    match language {
        "js" | "javascript" => return Err(ConfigError::FrontMatter(REFUSED.into())),
        "" | "yaml" => {}
        _ => return Ok(None),
    }
    let rest = &after_open[newline + 1..];
    let (front, after) = if let Some(after_close) = rest.strip_prefix("---") {
        ("", after_close)
    } else {
        match rest.find("\n---") {
            Some(index) => (&rest[..index], &rest[index + 4..]),
            None => return Ok(None),
        }
    };
    let front = front.strip_suffix('\r').unwrap_or(front);
    let body = after.strip_prefix('\r').unwrap_or(after);
    let body = body.strip_prefix('\n').unwrap_or(body);
    Ok(Some((front, body)))
}

fn yaml_to_value(front: &str) -> Result<Value, ConfigError> {
    if front.trim().is_empty() {
        return Ok(Value::Null);
    }
    // gray-matter hands the YAML reader the front matter with its closing newline, so a block scalar keeps its last line.
    let text = format!("{front}\n");
    yaml::load(&text).map_err(ConfigError::FrontMatter)
}

/// Joins a legacy separate `variant` into a string `model`, as `model#variant`. Anything already embedded stays.
pub fn join_legacy_variant(data: &mut Map<String, Value>) {
    let Some(Value::String(model)) = data.get("model") else {
        return;
    };
    if model.contains('#') {
        return;
    }
    let Some(Value::String(variant)) = data.get("variant") else {
        return;
    };
    if variant.is_empty() || variant.contains('#') {
        return;
    }
    let joined = format!("{model}#{variant}");
    data.insert("model".into(), Value::String(joined));
}

/// Repairs loosely written front matter. Returns the text unchanged when no front matter is found.
pub fn sanitize(content: &str) -> String {
    let Some((start, end)) = frontmatter_span(content) else {
        return content.to_string();
    };
    let frontmatter = &content[start..end];
    let mut flow: Option<FlowState> = None;
    let mut result: Vec<String> = Vec::new();
    for line in js_lines(frontmatter) {
        result.extend(repair_line(line, &mut flow));
    }
    let joined = result.join("\n");
    format!("{}{}{}", &content[..start], joined, &content[end..])
}

/// The byte span of the front matter text: after `---` and its newline, up to the first line break before `---`.
fn frontmatter_span(content: &str) -> Option<(usize, usize)> {
    let after = content.strip_prefix("---")?;
    let start = if let Some(rest) = after.strip_prefix("\r\n") {
        content.len() - rest.len()
    } else {
        content.len() - after.strip_prefix('\n')?.len()
    };
    let text = &content[start..];
    for (index, _) in text.char_indices() {
        let tail = &text[index..];
        if tail.starts_with("\r\n---") {
            return Some((start, start + index));
        }
        if tail.starts_with("\n---") {
            return Some((start, start + index));
        }
    }
    None
}

/// Splits text into lines the way `split(/\r?\n/)` does: a CR is removed only in front of a LF.
fn js_lines(text: &str) -> Vec<&str> {
    let pieces: Vec<&str> = text.split('\n').collect();
    let last = pieces.len() - 1;
    pieces
        .into_iter()
        .enumerate()
        .map(
            |(index, piece)| {
                if index < last { piece.strip_suffix('\r').unwrap_or(piece) } else { piece }
            },
        )
        .collect()
}

/// The lines one front matter line turns into. A value that fails as YAML becomes a block scalar.
fn repair_line(line: &str, flow: &mut Option<FlowState>) -> Vec<String> {
    if let Some(state) = flow.take() {
        *flow = scan_flow(line, state).state;
        return vec![line.to_string()];
    }
    let trimmed = line.trim();
    if trimmed.starts_with('#') || trimmed.is_empty() || line.starts_with(char::is_whitespace) {
        return vec![line.to_string()];
    }
    let Some((name, raw_value)) = split_entry(line) else {
        return vec![line.to_string()];
    };
    let value = raw_value.trim();
    if value.is_empty() || value.starts_with('"') || value.starts_with('\'') {
        return vec![line.to_string()];
    }
    if value.starts_with('[') || value.starts_with('{') {
        let scan = scan_flow(value, FlowState::default());
        if scan.status == FlowStatus::Open {
            *flow = scan.state;
        }
        if scan.status != FlowStatus::Trailing {
            return vec![line.to_string()];
        }
        return vec![format!("{name}: |-"), format!("  {value}")];
    }
    if !value.contains(':') || is_valid_yaml_line(line) {
        return vec![line.to_string()];
    }
    vec![format!("{name}: |-"), format!("  {value}")]
}

/// Splits `name: value` where name is an identifier. Anything else is not a top-level entry.
fn split_entry(line: &str) -> Option<(&str, &str)> {
    let mut chars = line.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let name_end = line
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
        .map_or(line.len(), |(index, _)| index);
    let name = &line[..name_end];
    let rest = line[name_end..].trim_start();
    let value = rest.strip_prefix(':')?;
    Some((name, value))
}

fn is_valid_yaml_line(line: &str) -> bool {
    yaml::is_valid(line)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FlowState {
    stack: Vec<char>,
    quote: Option<char>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowStatus {
    Open,
    Closed,
    Trailing,
    Invalid,
}

struct FlowScan {
    status: FlowStatus,
    state: Option<FlowState>,
}

/// Follows the brackets of a flow collection across lines, skipping quoted text and comments.
fn scan_flow(text: &str, state: FlowState) -> FlowScan {
    let mut stack = state.stack;
    let mut quote = state.quote;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let previous = if i == 0 { None } else { Some(chars[i - 1]) };
        match quote {
            Some('"') => {
                if ch == '\\' {
                    i += 2;
                    continue;
                }
                if ch == '"' {
                    quote = None;
                }
            }
            Some(_) => {
                if ch == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    quote = None;
                }
            }
            None => {
                if (ch == '"' || ch == '\'')
                    && previous.is_none_or(|p| p.is_whitespace() || "[{,:".contains(p))
                {
                    quote = Some(ch);
                } else if ch == '#' && previous.is_none_or(char::is_whitespace) {
                    break;
                } else if ch == '[' {
                    stack.push(']');
                } else if ch == '{' {
                    stack.push('}');
                } else if ch == ']' || ch == '}' {
                    if stack.last() != Some(&ch) {
                        return FlowScan { status: FlowStatus::Invalid, state: None };
                    }
                    stack.pop();
                    if stack.is_empty() {
                        let rest: String = chars[i + 1..].iter().collect();
                        let rest = rest.trim();
                        let status = if rest.is_empty() || rest.starts_with('#') {
                            FlowStatus::Closed
                        } else {
                            FlowStatus::Trailing
                        };
                        return FlowScan { status, state: None };
                    }
                }
            }
        }
        i += 1;
    }
    FlowScan { status: FlowStatus::Open, state: Some(FlowState { stack, quote }) }
}
