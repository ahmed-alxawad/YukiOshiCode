//! Reads settings text the way the TypeScript loader does: JSON with `//` and `/* */` comments and trailing commas.
//! Anything else is an error, so a broken file is never half read.

use serde_json::{Map, Value};

use crate::error::ConfigError;

/// Nesting deeper than this is refused. The limit keeps a hostile file from exhausting the stack.
const MAX_DEPTH: usize = 256;

/// Parses one JSON value with comments and trailing commas allowed.
pub fn parse(text: &str) -> Result<Value, ConfigError> {
    let mut parser = Parser { text, pos: 0 };
    parser.skip_trivia()?;
    let value = parser.value(0)?;
    parser.skip_trivia()?;
    if parser.pos != text.len() {
        return Err(parser.error());
    }
    Ok(value)
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn error(&self) -> ConfigError {
        let before = &self.text[..self.pos];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
        ConfigError::Jsonc { line, column }
    }

    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.pos += next.len_utf8();
        Some(next)
    }

    /// Skips white space, `//` line comments and `/* */` block comments.
    fn skip_trivia(&mut self) -> Result<(), ConfigError> {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() || c == '\u{feff}' => {
                    self.bump();
                }
                Some('/') if self.rest().starts_with("//") => {
                    while let Some(c) = self.bump() {
                        if c == '\n' || c == '\r' {
                            break;
                        }
                    }
                }
                Some('/') if self.rest().starts_with("/*") => {
                    let Some(end) = self.rest()[2..].find("*/") else {
                        return Err(self.error());
                    };
                    self.pos += end + 4;
                }
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, ConfigError> {
        if depth > MAX_DEPTH {
            return Err(self.error());
        }
        match self.peek() {
            Some('{') => self.object(depth),
            Some('[') => self.array(depth),
            Some('"') => self.string().map(Value::String),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            Some(_) => self.literal(),
            None => Err(self.error()),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, ConfigError> {
        self.bump();
        let mut map = Map::new();
        loop {
            self.skip_trivia()?;
            if self.peek() == Some('}') {
                self.bump();
                break;
            }
            if self.peek() != Some('"') {
                return Err(self.error());
            }
            let key = self.string()?;
            self.skip_trivia()?;
            if self.bump() != Some(':') {
                return Err(self.error());
            }
            self.skip_trivia()?;
            let value = self.value(depth + 1)?;
            // Like JSON.parse, a repeated key keeps its first place and takes the last value.
            map.insert(key, value);
            self.skip_trivia()?;
            match self.bump() {
                Some(',') => continue,
                Some('}') => break,
                _ => return Err(self.error()),
            }
        }
        Ok(Value::Object(map))
    }

    fn array(&mut self, depth: usize) -> Result<Value, ConfigError> {
        self.bump();
        let mut items = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.peek() == Some(']') {
                self.bump();
                break;
            }
            items.push(self.value(depth + 1)?);
            self.skip_trivia()?;
            match self.bump() {
                Some(',') => continue,
                Some(']') => break,
                _ => return Err(self.error()),
            }
        }
        Ok(Value::Array(items))
    }

    /// Reads a double-quoted string; the escapes are checked by serde_json.
    fn string(&mut self) -> Result<String, ConfigError> {
        let start = self.pos;
        self.bump();
        loop {
            match self.bump() {
                Some('\\') => {
                    self.bump();
                }
                Some('"') => break,
                Some(_) => {}
                None => return Err(self.error()),
            }
        }
        serde_json::from_str::<String>(&self.text[start..self.pos]).map_err(|_| self.error())
    }

    fn number(&mut self) -> Result<Value, ConfigError> {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
        {
            self.bump();
        }
        serde_json::from_str::<Value>(&self.text[start..self.pos]).map_err(|_| self.error())
    }

    fn literal(&mut self) -> Result<Value, ConfigError> {
        for (word, value) in
            [("true", Value::Bool(true)), ("false", Value::Bool(false)), ("null", Value::Null)]
        {
            if self.rest().starts_with(word) {
                self.pos += word.len();
                return Ok(value);
            }
        }
        Err(self.error())
    }
}
