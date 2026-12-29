//! Best-effort parsing of JSON that is still arriving.
//!
//! A port of the TypeScript partial parser with every partial value allowed (its `Allow.ALL`
//! default). The text is read as bytes: every character the parser looks at is ASCII, so the
//! cut points always fall on character boundaries.

use serde_json::{Map, Value};

/// Nesting deeper than this is not read, so a hostile stream cannot exhaust the stack.
const MAX_DEPTH: usize = 128;

/// The value of an unfinished JSON text, or `None` when nothing can be read yet.
pub fn parse(raw: &str) -> Option<Value> {
    let input = raw.trim();
    if input.is_empty() {
        return None;
    }
    if let Some(value) = decode(input.as_bytes()) {
        return Some(value);
    }
    let repaired = repair(input);
    if repaired != input
        && let Some(value) = decode(repaired.as_bytes())
    {
        return Some(value);
    }
    match Parser::new(input.as_bytes()).parse_root() {
        Some(value) => Some(value),
        None if repaired != input => Parser::new(repaired.as_bytes()).parse_root(),
        None => None,
    }
}

/// A complete JSON text, or `None`.
fn decode(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes).ok()
}

/// Escapes what a string may not carry raw and drops escapes JSON does not know.
fn repair(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() + 8);
    let mut quoted = false;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        index += 1;
        if !quoted {
            out.push(byte);
            quoted = byte == b'"';
        } else if byte == b'"' {
            out.push(byte);
            quoted = false;
        } else if byte == b'\\' {
            index = repair_escape(bytes, index, &mut out);
        } else {
            push_control_escaped(byte, &mut out);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Writes the escape that starts before `index`, returning the index after what it consumed.
fn repair_escape(bytes: &[u8], index: usize, out: &mut Vec<u8>) -> usize {
    let next = bytes.get(index).copied();
    if next == Some(b'u') && is_hex4(bytes.get(index + 1..index + 5)) {
        out.extend_from_slice(b"\\u");
        out.extend_from_slice(&bytes[index + 1..index + 5]);
        return index + 5;
    }
    match next {
        Some(byte) if b"\"\\/bfnrtu".contains(&byte) => {
            out.extend_from_slice(&[b'\\', byte]);
            index + 1
        }
        _ => {
            out.extend_from_slice(b"\\\\");
            index
        }
    }
}

fn is_hex4(digits: Option<&[u8]>) -> bool {
    digits.is_some_and(|digits| digits.len() == 4 && digits.iter().all(u8::is_ascii_hexdigit))
}

fn push_control_escaped(byte: u8, out: &mut Vec<u8>) {
    if byte <= 0x1f {
        out.extend_from_slice(format!("\\u{byte:04x}").as_bytes());
    } else {
        out.push(byte);
    }
}

/// A failed read: the text ends too early or cannot be understood.
#[derive(Debug)]
struct Stop;

type Step<T> = Result<T, Stop>;

/// The text, read from `index`, one value at a time.
struct Parser<'a> {
    text: &'a [u8],
    index: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a [u8]) -> Self {
        Self { text, index: 0, depth: 0 }
    }

    fn parse_root(&mut self) -> Option<Value> {
        self.parse_any().ok()
    }

    fn at(&self, index: usize) -> Option<u8> {
        self.text.get(index).copied()
    }

    /// The bytes between two indexes, clamped like JavaScript's `substring`.
    fn span(&self, from: isize, to: isize) -> &'a [u8] {
        let len = self.text.len() as isize;
        let (mut low, mut high) = (from.clamp(0, len), to.clamp(0, len));
        if low > high {
            std::mem::swap(&mut low, &mut high);
        }
        &self.text[low as usize..high as usize]
    }

    fn last_index_of(&self, byte: u8) -> isize {
        self.text.iter().rposition(|&found| found == byte).map_or(-1, |at| at as isize)
    }

    fn skip_blank(&mut self) {
        while self.at(self.index).is_some_and(|byte| b" \n\r\t".contains(&byte)) {
            self.index += 1;
        }
    }

    fn parse_any(&mut self) -> Step<Value> {
        self.skip_blank();
        match self.at(self.index) {
            None => Err(Stop),
            Some(b'"') => self.parse_str().map(Value::String),
            Some(b'{') => self.nested(Self::parse_obj),
            Some(b'[') => self.nested(Self::parse_arr),
            Some(_) => match self.parse_literal() {
                Some(value) => Ok(value),
                None => self.parse_num(),
            },
        }
    }

    fn nested(&mut self, parse: fn(&mut Self) -> Value) -> Step<Value> {
        if self.depth >= MAX_DEPTH {
            return Err(Stop);
        }
        self.depth += 1;
        let value = parse(self);
        self.depth -= 1;
        Ok(value)
    }

    /// `null`, `true`, `false` and the non-finite numbers, complete or cut short. JSON cannot
    /// carry the non-finite ones, so they become `null`, as `JSON.stringify` writes them.
    fn parse_literal(&mut self) -> Option<Value> {
        let candidates: [(&str, usize, Value); 6] = [
            ("null", 1, Value::Null),
            ("true", 1, Value::Bool(true)),
            ("false", 1, Value::Bool(false)),
            ("Infinity", 1, Value::Null),
            ("-Infinity", 2, Value::Null),
            ("NaN", 1, Value::Null),
        ];
        for (word, min_remaining, value) in candidates {
            if let Some(taken) = self.take_word(word.as_bytes(), min_remaining) {
                self.index += taken;
                return Some(value);
            }
        }
        None
    }

    /// The length of `word` when it starts here, or when the text ends inside it.
    fn take_word(&self, word: &[u8], min_remaining: usize) -> Option<usize> {
        let rest = self.text.get(self.index..).unwrap_or_default();
        if rest.starts_with(word) {
            return Some(word.len());
        }
        let partial = rest.len() < word.len() && rest.len() >= min_remaining;
        (partial && word.starts_with(rest)).then_some(rest.len())
    }

    fn parse_str(&mut self) -> Step<String> {
        let start = self.index;
        let mut escape = false;
        self.index += 1;
        while self.index < self.text.len()
            && (self.text[self.index] != b'"' || (escape && self.text[self.index - 1] == b'\\'))
        {
            escape = self.text[self.index] == b'\\' && !escape;
            self.index += 1;
        }
        if self.at(self.index) == Some(b'"') {
            self.index += 1;
            let end = self.index - usize::from(escape);
            return decode_string(self.span(start as isize, end as isize));
        }
        self.partial_str(start, escape)
    }

    /// An unterminated string: as much as reads cleanly, else the text before the last backslash.
    fn partial_str(&self, start: usize, escape: bool) -> Step<String> {
        let end = (self.index - usize::from(escape)) as isize;
        let whole = close_string(self.span(start as isize, end));
        if let Ok(text) = decode_string(&whole) {
            return Ok(text);
        }
        let cut = self.last_index_of(b'\\');
        let before = close_string(self.span(start as isize, cut));
        decode_string(&before)
    }

    fn parse_obj(&mut self) -> Value {
        self.index += 1;
        self.skip_blank();
        let mut object = Map::new();
        while self.at(self.index) != Some(b'}') {
            self.skip_blank();
            if self.index >= self.text.len() || self.object_entry(&mut object).is_err() {
                return Value::Object(object);
            }
        }
        self.index += 1;
        Value::Object(object)
    }

    fn object_entry(&mut self, object: &mut Map<String, Value>) -> Step<()> {
        let key = self.parse_str()?;
        self.skip_blank();
        self.index += 1;
        let value = self.parse_any()?;
        object.insert(key, value);
        self.skip_blank();
        self.skip_comma();
        Ok(())
    }

    fn parse_arr(&mut self) -> Value {
        self.index += 1;
        let mut array = Vec::new();
        while self.at(self.index) != Some(b']') {
            match self.parse_any() {
                Ok(value) => array.push(value),
                Err(Stop) => return Value::Array(array),
            }
            self.skip_blank();
            self.skip_comma();
        }
        self.index += 1;
        Value::Array(array)
    }

    fn skip_comma(&mut self) {
        if self.at(self.index) == Some(b',') {
            self.index += 1;
        }
    }

    fn parse_num(&mut self) -> Step<Value> {
        if self.index == 0 {
            return self.parse_leading_num();
        }
        let start = self.index;
        if self.at(self.index) == Some(b'-') {
            self.index += 1;
        }
        while self.at(self.index).is_some_and(|byte| !b",]}".contains(&byte)) {
            self.index += 1;
        }
        let token = self.span(start as isize, self.index as isize);
        if let Some(value) = decode(token) {
            return Ok(value);
        }
        if token == b"-" {
            return Err(Stop);
        }
        decode(self.span(start as isize, self.last_index_of(b'e'))).ok_or(Stop)
    }

    /// A number that starts the whole text, where the text may end in a stray exponent marker.
    fn parse_leading_num(&self) -> Step<Value> {
        if self.text == b"-" {
            return Err(Stop);
        }
        if let Some(value) = decode(self.text) {
            return Ok(value);
        }
        decode(self.span(0, self.last_index_of(b'e'))).ok_or(Stop)
    }
}

/// Closes a string that was cut short, so it can be decoded as JSON.
fn close_string(body: &[u8]) -> Vec<u8> {
    let mut closed = body.to_vec();
    closed.push(b'"');
    closed
}

fn decode_string(quoted: &[u8]) -> Step<String> {
    serde_json::from_slice::<String>(quoted).map_err(|_| Stop)
}
