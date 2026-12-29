//! Reads the YAML of front matter with the rules of js-yaml 3.15, the reader that gray-matter uses in the TypeScript
//! loader. The document structure comes from the yaml-rust2 event parser, which gives each scalar as raw text. Every
//! plain scalar is then typed the way js-yaml types it, and mapping keys are merged and checked the way js-yaml does.
//!
//! A JavaScript value that JSON cannot hold is written in the golden encoding: a date as `{"$date": ISO}` and a
//! number that is not finite as `{"$number": "NaN" | "Infinity" | "-Infinity"}`. The settings schema refuses such an
//! object where it expects a string or a number, as it refuses a Date or NaN.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use fancy_regex::Regex;
use serde_json::{Map, Value, json};
use yaml_rust2::parser::{Event, Parser, Tag};
use yaml_rust2::scanner::TScalarStyle;

/// js-yaml refuses a document whose merge keys exceed this count.
const MAX_MERGE_KEYS: usize = 10_000;
/// js-yaml refuses a merge sequence longer than this.
const MAX_MERGE_SEQUENCE: usize = 100;
/// The largest time a JavaScript Date holds, in milliseconds either side of the epoch.
const MAX_DATE_MS: i64 = 8_640_000_000_000_000;
const MS_PER_DAY: i64 = 86_400_000;

/// Reads one YAML document. Text that js-yaml refuses (or that the YAML reader cannot parse) gives an error with the
/// reason. An explicit tag is refused, because js-yaml would type the value by that tag.
pub fn load(text: &str) -> Result<Value, String> {
    let events = collect_events(text)?;
    if events.iter().filter(|event| matches!(event, Event::DocumentStart)).count() > 1 {
        return Err("expected a single document in the stream".into());
    }
    let mut reader = Reader { events, position: 0, anchors: HashMap::new(), merge_work: 0 };
    reader.skip_to_document();
    if reader.at_document_end() {
        return Ok(Value::Null);
    }
    let root = reader.node()?;
    if reader.position < reader.events.len() {
        return Err("the front matter has content after its end".into());
    }
    Ok(root)
}

fn collect_events(text: &str) -> Result<Vec<Event>, String> {
    let mut parser = Parser::new(text.chars());
    let mut events = Vec::new();
    loop {
        let (event, _) = parser.next_token().map_err(|error| error.to_string())?;
        match event {
            Event::StreamEnd => return Ok(events),
            Event::StreamStart | Event::Nothing | Event::DocumentEnd => {}
            other => events.push(other),
        }
    }
}

/// Walks the events of one document. Anchors are kept as the values they name, so an alias is a copy of that value.
struct Reader {
    events: Vec<Event>,
    position: usize,
    anchors: HashMap<usize, Value>,
    merge_work: usize,
}

/// A mapping key after js-yaml's rules: text, or a merge key that copies the entries of its value.
enum Key {
    Text(String),
    Merge,
}

impl Reader {
    fn skip_to_document(&mut self) {
        if matches!(self.events.get(self.position), Some(Event::DocumentStart)) {
            self.position += 1;
        }
    }

    fn at_document_end(&self) -> bool {
        self.position >= self.events.len()
            || matches!(self.events.get(self.position), Some(Event::DocumentStart))
    }

    fn next_event(&mut self) -> Result<&Event, String> {
        let event = self.events.get(self.position).ok_or("the document ends early")?;
        self.position += 1;
        Ok(event)
    }

    fn node(&mut self) -> Result<Value, String> {
        let event = self.next_event()?.clone();
        match event {
            Event::Scalar(text, style, anchor, tag) => {
                let value = scalar_with_tag(&text, style, tag.as_ref())?;
                self.remember(anchor, &value);
                Ok(value)
            }
            Event::SequenceStart(anchor, tag) => {
                collection_tag(tag.as_ref(), SEQ_TAG)?;
                let mut items = Vec::new();
                while !matches!(self.peek()?, Event::SequenceEnd) {
                    items.push(self.node()?);
                }
                self.position += 1;
                let value = Value::Array(items);
                self.remember(anchor, &value);
                Ok(value)
            }
            Event::MappingStart(anchor, tag) => {
                collection_tag(tag.as_ref(), MAP_TAG)?;
                let value = self.mapping()?;
                self.remember(anchor, &value);
                Ok(value)
            }
            Event::Alias(id) => {
                self.anchors.get(&id).cloned().ok_or_else(|| "unidentified alias".to_string())
            }
            _ => Err("the front matter has an unexpected structure".into()),
        }
    }

    fn peek(&self) -> Result<&Event, String> {
        self.events
            .get(self.position)
            .ok_or_else(|| "the front matter ends inside a collection".to_string())
    }

    fn remember(&mut self, anchor: usize, value: &Value) {
        if anchor != 0 {
            self.anchors.insert(anchor, value.clone());
        }
    }

    /// A mapping in js-yaml's order: a key already present is an error unless a merge put it there, and a merge never
    /// replaces a key that is already present.
    fn mapping(&mut self) -> Result<Value, String> {
        let mut map = Map::new();
        let mut overridable: HashSet<String> = HashSet::new();
        while !matches!(self.peek()?, Event::MappingEnd) {
            let key = self.key()?;
            let value = self.node()?;
            match key {
                Key::Merge => self.merge(&mut map, &mut overridable, value)?,
                Key::Text(name) => {
                    if !overridable.contains(&name) && map.contains_key(&name) {
                        return Err("duplicated mapping key".into());
                    }
                    map.insert(name.clone(), value);
                    overridable.remove(&name);
                }
            }
        }
        self.position += 1;
        Ok(Value::Object(in_js_order(map)))
    }

    fn key(&mut self) -> Result<Key, String> {
        let event = self.next_event()?.clone();
        match event {
            Event::Scalar(text, style, anchor, tag) => {
                if tag.is_none() && style == TScalarStyle::Plain && text == "<<" {
                    return Ok(Key::Merge);
                }
                let value = scalar_with_tag(&text, style, tag.as_ref())?;
                self.remember(anchor, &value);
                Ok(Key::Text(value_key(&value)?))
            }
            Event::Alias(id) => {
                let value = self.anchors.get(&id).cloned().ok_or("unidentified alias")?;
                Ok(Key::Text(value_key(&value)?))
            }
            _ => Err("complex mapping keys are not read".into()),
        }
    }

    /// `<<`: each source mapping (or a sequence of them) adds the keys the mapping does not have yet.
    fn merge(
        &mut self,
        map: &mut Map<String, Value>,
        overridable: &mut HashSet<String>,
        value: Value,
    ) -> Result<(), String> {
        let sources = match value {
            Value::Array(items) => {
                if items.len() > MAX_MERGE_SEQUENCE {
                    return Err("abnormal merge sequence size".into());
                }
                items
            }
            single => vec![single],
        };
        for source in sources {
            self.charge_merge()?;
            let entries: Vec<(String, Value)> = match source {
                Value::Object(object) => object.into_iter().collect(),
                Value::Array(items) => items
                    .into_iter()
                    .enumerate()
                    .map(|(index, item)| (index.to_string(), item))
                    .collect(),
                _ => {
                    return Err(
                        "cannot merge mappings; the provided source object is unacceptable".into(),
                    );
                }
            };
            for (name, item) in entries {
                self.charge_merge()?;
                if !map.contains_key(&name) {
                    map.insert(name.clone(), item);
                    overridable.insert(name);
                }
            }
        }
        Ok(())
    }

    fn charge_merge(&mut self) -> Result<(), String> {
        self.merge_work += 1;
        if self.merge_work > MAX_MERGE_KEYS {
            return Err(format!("merge keys exceeded maxTotalMergeKeys ({MAX_MERGE_KEYS})"));
        }
        Ok(())
    }
}

const STR_TAG: &str = "tag:yaml.org,2002:str";
const INT_TAG: &str = "tag:yaml.org,2002:int";
const FLOAT_TAG: &str = "tag:yaml.org,2002:float";
const BOOL_TAG: &str = "tag:yaml.org,2002:bool";
const NULL_TAG: &str = "tag:yaml.org,2002:null";
const BINARY_TAG: &str = "tag:yaml.org,2002:binary";
const SEQ_TAG: &str = "tag:yaml.org,2002:seq";
const MAP_TAG: &str = "tag:yaml.org,2002:map";

/// The full name of an explicit tag. The reader expands `!!` to the YAML tag prefix and keeps a verbatim tag whole.
/// A local tag such as `!foo` names nothing this reader knows, so the caller refuses it.
fn tag_name(tag: &Tag) -> Result<String, String> {
    if tag.handle.is_empty() {
        Ok(tag.suffix.clone())
    } else {
        Ok(format!("{}{}", tag.handle, tag.suffix))
    }
}

/// A collection may carry only the tags that name a collection the same way it is written.
fn collection_tag(tag: Option<&Tag>, expected: &str) -> Result<(), String> {
    match tag {
        None => Ok(()),
        Some(tag) if tag_name(tag)? == expected => Ok(()),
        Some(_) => Err("unknown YAML tag in front matter".into()),
    }
}

/// A scalar with its explicit tag applied the way js-yaml applies it: the tag decides the type, and a value the tag
/// cannot hold is an error. A tag js-yaml does not read in this reader is refused.
fn scalar_with_tag(text: &str, style: TScalarStyle, tag: Option<&Tag>) -> Result<Value, String> {
    let Some(tag) = tag else {
        return scalar_value(text, style);
    };
    let name = tag_name(tag)?;
    match name.as_str() {
        STR_TAG => Ok(Value::String(text.to_string())),
        INT_TAG => integer(text)
            .map(number_value)
            .ok_or_else(|| "the !!int tag cannot hold this value".into()),
        FLOAT_TAG => float(text)
            .map(number_value)
            .ok_or_else(|| "the !!float tag cannot hold this value".into()),
        BOOL_TAG => match text {
            "true" | "True" | "TRUE" => Ok(Value::Bool(true)),
            "false" | "False" | "FALSE" => Ok(Value::Bool(false)),
            _ => Err("the !!bool tag cannot hold this value".into()),
        },
        NULL_TAG => match text {
            "" | "~" | "null" | "Null" | "NULL" => Ok(Value::Null),
            _ => Err("the !!null tag cannot hold this value".into()),
        },
        BINARY_TAG => binary_bytes(text)
            .map(|bytes| json!({ "$binary": hex(&bytes) }))
            .ok_or_else(|| "the !!binary tag cannot hold this value".into()),
        _ => Err("unknown YAML tag in front matter".into()),
    }
}

/// The bytes of a `!!binary` value, decoded as js-yaml 3 decodes them: line breaks and padding are skipped, and the
/// base64 digits must leave a whole number of bytes. Returns None when js-yaml would refuse the value.
fn binary_bytes(text: &str) -> Option<Vec<u8>> {
    const MAP: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=\n\r";
    let mut bitlen = 0usize;
    for byte in text.bytes() {
        let code = MAP.iter().position(|&m| m == byte)?;
        if code > 64 {
            continue;
        }
        bitlen += 6;
    }
    if !bitlen.is_multiple_of(8) {
        return None;
    }
    let input: Vec<u8> = text.bytes().filter(|&b| !matches!(b, b'\r' | b'\n' | b'=')).collect();
    let digit = |byte: u8| MAP.iter().position(|&m| m == byte).map_or(0, |index| index as i32);
    let mut bits: i32 = 0;
    let mut result: Vec<u8> = Vec::new();
    for (index, &byte) in input.iter().enumerate() {
        if index % 4 == 0 && index > 0 {
            result.extend([(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
        }
        bits = bits.wrapping_shl(6) | digit(byte);
    }
    match input.len() % 4 * 6 {
        0 => result.extend([(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]),
        18 => result.extend([(bits >> 10) as u8, (bits >> 2) as u8]),
        12 => result.push((bits >> 4) as u8),
        _ => {}
    }
    Some(result)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The value of a scalar. Only a plain scalar is typed; a quoted or block scalar is always text.
fn scalar_value(text: &str, style: TScalarStyle) -> Result<Value, String> {
    match style {
        TScalarStyle::Plain => plain_value(text),
        _ => Ok(Value::String(text.to_string())),
    }
}

/// The type js-yaml gives a plain scalar, in its order: null, boolean, integer, float, timestamp, then text.
fn plain_value(text: &str) -> Result<Value, String> {
    if text.is_empty() || matches!(text, "~" | "null" | "Null" | "NULL") {
        return Ok(Value::Null);
    }
    match text {
        "true" | "True" | "TRUE" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(Value::Bool(false)),
        _ => {}
    }
    if let Some(number) = integer(text) {
        return Ok(number_value(number));
    }
    if let Some(number) = float(text) {
        return Ok(number_value(number));
    }
    if let Some(time) = timestamp(text)? {
        return Ok(json!({ "$date": iso_string(time) }));
    }
    Ok(Value::String(text.to_string()))
}

/// A mapping key as js-yaml stores it: the string that `String(value)` gives.
fn value_key(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Null => Ok("null".into()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Number(number) => Ok(js_number_string(number.as_f64().unwrap_or(f64::NAN))),
        Value::Object(object) => match (object.get("$number"), object.get("$date")) {
            (Some(Value::String(text)), _) => Ok(text.clone()),
            _ => Err("this mapping key is not read".into()),
        },
        _ => Err("complex mapping keys are not read".into()),
    }
}

/// A number as JSON holds it, or the golden encoding when it is not finite.
fn number_value(number: f64) -> Value {
    if !number.is_finite() {
        return json!({ "$number": js_number_string(number) });
    }
    if number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0 {
        return json!(number as i64);
    }
    Value::Number(
        serde_json::Number::from_f64(number).unwrap_or_else(|| serde_json::Number::from(0)),
    )
}

/// `Number.prototype.toString`: integers and moderate values in plain notation, the rest in exponent notation.
fn js_number_string(number: f64) -> String {
    if number.is_nan() {
        return "NaN".into();
    }
    if number.is_infinite() {
        return if number > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if number == 0.0 {
        return "0".into();
    }
    let magnitude = number.abs();
    if (1e-6..1e21).contains(&magnitude) {
        return format!("{number}");
    }
    let exponent_form = format!("{number:e}");
    match exponent_form.split_once('e') {
        Some((mantissa, exponent)) => {
            let exponent: i32 = exponent.parse().unwrap_or(0);
            let sign = if exponent < 0 { "-" } else { "+" };
            format!("{mantissa}e{sign}{}", exponent.abs())
        }
        None => exponent_form,
    }
}

/// js-yaml's integer type: decimal, `0b` binary, `0x` hex, a leading zero for octal, underscores, and base 60.
fn integer(text: &str) -> Option<f64> {
    let (sign, unsigned) = split_sign(text);
    let bytes = unsigned.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_digit() {
        return None;
    }
    if first == b'0' && bytes.len() > 1 {
        return prefixed_integer(&unsigned[1..]).map(|value| sign * value);
    }
    if unsigned.ends_with('_') || unsigned.starts_with('_') {
        return None;
    }
    if unsigned.contains(':') {
        return sexagesimal_integer(&unsigned.replace('_', "")).map(|value| sign * value);
    }
    if !unsigned.bytes().all(|byte| byte.is_ascii_digit() || byte == b'_') {
        return None;
    }
    let digits: String = unsigned.chars().filter(|c| *c != '_').collect();
    digits.parse::<f64>().ok().map(|value| sign * value)
}

/// The part of an integer after its leading zero: binary, hex, or octal digits, with underscores allowed.
fn prefixed_integer(rest: &str) -> Option<f64> {
    let (base, digits) = match rest.as_bytes().first() {
        Some(b'b') => (2, &rest[1..]),
        Some(b'x') => (16, &rest[1..]),
        _ => (8, rest),
    };
    let body: Vec<char> = digits.chars().collect();
    if body.last() == Some(&'_') {
        return None;
    }
    let mut value = 0.0f64;
    let mut seen = false;
    for ch in body {
        if ch == '_' {
            continue;
        }
        let digit = ch.to_digit(base)?;
        value = value * f64::from(base) + f64::from(digit);
        seen = true;
    }
    seen.then_some(value)
}

fn split_sign(text: &str) -> (f64, &str) {
    match text.as_bytes().first() {
        Some(b'-') => (-1.0, &text[1..]),
        Some(b'+') => (1.0, &text[1..]),
        _ => (1.0, text),
    }
}

/// An integer written in base 60, such as `1:20`. Every group after the first is 0 to 59, as js-yaml requires.
fn sexagesimal_integer(text: &str) -> Option<f64> {
    let groups: Vec<&str> = text.split(':').collect();
    let first = groups.first()?;
    if first.is_empty() || !first.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let valid_rest = groups[1..].iter().all(|group| {
        (1..=2).contains(&group.len())
            && group.bytes().all(|byte| byte.is_ascii_digit())
            && group.parse::<u32>().is_ok_and(|n| n <= 59)
    });
    if !valid_rest {
        return None;
    }
    base60(&groups)
}

/// Base-60 digits, most significant first, as js-yaml adds them up.
fn base60(groups: &[&str]) -> Option<f64> {
    let mut value = 0.0;
    let mut weight = 1.0;
    for group in groups.iter().rev() {
        let number: f64 = group.parse().ok()?;
        value += number * weight;
        weight *= 60.0;
    }
    Some(value)
}

/// js-yaml's float type: the same patterns as its regular expression, with `.inf` and `.nan` spellings.
fn float(text: &str) -> Option<f64> {
    let matches =
        float_pattern().as_ref().is_some_and(|pattern| pattern.is_match(text).unwrap_or(false));
    if text.ends_with('_') || !matches {
        return None;
    }
    let cleaned = text.replace('_', "").to_ascii_lowercase();
    let (sign, body) = split_sign(&cleaned);
    match body {
        ".inf" => Some(sign * f64::INFINITY),
        ".nan" => Some(f64::NAN),
        _ if body.contains(':') => {
            let groups: Vec<&str> = body.split(':').collect();
            base60(&groups).map(|value| sign * value)
        }
        _ => body.parse::<f64>().ok().map(|value| sign * value),
    }
}

/// The float pattern. A pattern that does not compile reads as no match, so the text stays a string.
fn float_pattern() -> &'static Option<Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"^(?:[-+]?(?:0|[1-9][0-9_]*)(?:\.[0-9_]*)?(?:[eE][-+]?[0-9]+)?|\.[0-9_]+(?:[eE][-+]?[0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$",
        )
        .ok()
    })
}

/// js-yaml's timestamp type: a calendar date, or a date with a time and an optional zone. Returns the instant in
/// milliseconds, or None when the text is not a timestamp. A date the JavaScript Date cannot hold is an error.
fn timestamp(text: &str) -> Result<Option<i64>, String> {
    let (date_re, stamp_re) = timestamp_patterns();
    let date_caps = date_re.as_ref().and_then(|pattern| pattern.captures(text).ok().flatten());
    if let Some(caps) = date_caps {
        let year = group_number(&caps, 1);
        let month = group_number(&caps, 2) - 1;
        let day = group_number(&caps, 3);
        return checked_time(utc_ms(year, month, day, 0, 0, 0, 0)).map(Some);
    }
    let Some(caps) = stamp_re.as_ref().and_then(|pattern| pattern.captures(text).ok().flatten())
    else {
        return Ok(None);
    };
    let year = group_number(&caps, 1);
    let month = group_number(&caps, 2) - 1;
    let day = group_number(&caps, 3);
    let hour = group_number(&caps, 4);
    let minute = group_number(&caps, 5);
    let second = group_number(&caps, 6);
    let fraction = caps.get(7).map_or(0, |m| {
        let padded = format!("{:0<3}", &m.as_str()[..m.as_str().len().min(3)]);
        padded.parse::<i64>().unwrap_or(0)
    });
    let mut time = utc_ms(year, month, day, hour, minute, second, fraction);
    if let Some(sign) = caps.get(9) {
        let zone_hour = group_number(&caps, 10);
        let zone_minute = caps.get(11).map_or(0, |m| m.as_str().parse::<i64>().unwrap_or(0));
        let delta = (zone_hour * 60 + zone_minute) * 60_000;
        time -= if sign.as_str() == "-" { -delta } else { delta };
    }
    checked_time(time).map(Some)
}

/// The date and timestamp patterns. A pattern that does not compile matches nothing, so the text stays a string.
fn timestamp_patterns() -> (&'static Option<Regex>, &'static Option<Regex>) {
    static DATE: OnceLock<Option<Regex>> = OnceLock::new();
    static STAMP: OnceLock<Option<Regex>> = OnceLock::new();
    let date =
        DATE.get_or_init(|| Regex::new(r"^([0-9][0-9][0-9][0-9])-([0-9][0-9])-([0-9][0-9])$").ok());
    let stamp = STAMP.get_or_init(|| {
        Regex::new(
            r"^([0-9][0-9][0-9][0-9])-([0-9][0-9]?)-([0-9][0-9]?)(?:[Tt]|[ \t]+)([0-9][0-9]?):([0-9][0-9]):([0-9][0-9])(?:\.([0-9]*))?(?:[ \t]*(Z|([-+])([0-9][0-9]?)(?::([0-9][0-9]))?))?$",
        )
        .ok()
    });
    (date, stamp)
}

fn group_number(caps: &fancy_regex::Captures<'_>, index: usize) -> i64 {
    caps.get(index).and_then(|m| m.as_str().parse::<i64>().ok()).unwrap_or(0)
}

/// `Date.UTC`: years 0 to 99 mean 1900 to 1999, and months, days and times past their range carry into the next unit.
fn utc_ms(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    millis: i64,
) -> i64 {
    let year = if (0..=99).contains(&year) { year + 1900 } else { year };
    let years = year + month.div_euclid(12);
    let month_of_year = month.rem_euclid(12);
    let days = days_from_civil(years, month_of_year + 1, 1) + day - 1;
    days * MS_PER_DAY + hour * 3_600_000 + minute * 60_000 + second * 1000 + millis
}

fn checked_time(ms: i64) -> Result<i64, String> {
    if ms.abs() > MAX_DATE_MS {
        return Err("front matter has a date outside the range a JavaScript Date holds".into());
    }
    Ok(ms)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The ISO 8601 text of an instant, as `Date.prototype.toISOString` writes it.
fn iso_string(ms: i64) -> String {
    let days = ms.div_euclid(MS_PER_DAY);
    let in_day = ms.rem_euclid(MS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = in_day / 3_600_000;
    let minute = in_day / 60_000 % 60;
    let second = in_day / 1000 % 60;
    let millis = in_day % 1000;
    let year_text = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{}{:06}", if year < 0 { '-' } else { '+' }, year.abs())
    };
    format!("{year_text}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The keys of a mapping in the order a JavaScript object lists them: whole-number keys first, in ascending order,
/// then the others in the order they were written. The order decides which permission rule matches first.
fn in_js_order(map: Map<String, Value>) -> Map<String, Value> {
    let mut index_keys: Vec<(u64, String)> =
        map.keys().filter_map(|key| array_index(key).map(|index| (index, key.clone()))).collect();
    if index_keys.is_empty() {
        return map;
    }
    index_keys.sort();
    let mut ordered = Map::new();
    for (_, key) in &index_keys {
        if let Some(value) = map.get(key) {
            ordered.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in &map {
        if array_index(key).is_none() {
            ordered.insert(key.clone(), value.clone());
        }
    }
    ordered
}

/// The number of a canonical array index (no sign, no leading zero, below 2^32 - 1), or None.
fn array_index(key: &str) -> Option<u64> {
    let canonical =
        key == "0" || (!key.starts_with('0') && key.bytes().all(|byte| byte.is_ascii_digit()));
    if !canonical || key.is_empty() {
        return None;
    }
    key.parse::<u64>().ok().filter(|index| *index < 4_294_967_295)
}

/// Whether a text is valid YAML for js-yaml, used by the repair of loosely written front matter.
pub fn is_valid(text: &str) -> bool {
    load(text).is_ok()
}
