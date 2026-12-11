//! Minimal JSON reader built on the standard library only.
//!
//! The harness must parse `utiny --error-format json` output and `utiny info
//! --format json`, but it may not add a third-party crate: AGENTS.md R5 forbids
//! dependency changes without human approval, and a harness that perturbs the
//! workspace it measures cannot be trusted. Serialization lives in
//! `json_write.rs`.

use std::collections::BTreeMap;

/// A parsed JSON value. Objects keep keys sorted so serialized output is stable.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    /// Looks up an object member. Returns `None` for every other shape.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(map) => map.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }
}

/// Parses one JSON document. Trailing whitespace is allowed, trailing data is not.
pub fn parse(input: &str) -> Result<Json, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut cursor = 0usize;
    let value = parse_value(&chars, &mut cursor)?;
    skip_whitespace(&chars, &mut cursor);
    if cursor != chars.len() {
        return Err(format!("trailing data at offset {cursor}"));
    }
    Ok(value)
}

/// Parses a newline-delimited stream, skipping blank lines.
pub fn parse_ndjson(input: &str) -> Result<Vec<Json>, String> {
    let mut values = Vec::new();
    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        values.push(parse(line).map_err(|error| format!("line {}: {error}", index + 1))?);
    }
    Ok(values)
}

fn skip_whitespace(chars: &[char], cursor: &mut usize) {
    while *cursor < chars.len() && chars[*cursor].is_whitespace() {
        *cursor += 1;
    }
}

fn parse_value(chars: &[char], cursor: &mut usize) -> Result<Json, String> {
    skip_whitespace(chars, cursor);
    let Some(&ch) = chars.get(*cursor) else {
        return Err("unexpected end of input".to_owned());
    };
    match ch {
        '{' => parse_object(chars, cursor),
        '[' => parse_array(chars, cursor),
        '"' => parse_string(chars, cursor).map(Json::Str),
        't' => expect_literal(chars, cursor, "true").map(|()| Json::Bool(true)),
        'f' => expect_literal(chars, cursor, "false").map(|()| Json::Bool(false)),
        'n' => expect_literal(chars, cursor, "null").map(|()| Json::Null),
        _ => parse_number(chars, cursor),
    }
}

fn expect_literal(chars: &[char], cursor: &mut usize, word: &str) -> Result<(), String> {
    for expected in word.chars() {
        if chars.get(*cursor) != Some(&expected) {
            return Err(format!("expected {word} at offset {cursor}"));
        }
        *cursor += 1;
    }
    Ok(())
}

fn parse_object(chars: &[char], cursor: &mut usize) -> Result<Json, String> {
    *cursor += 1;
    let mut map = BTreeMap::new();
    skip_whitespace(chars, cursor);
    if chars.get(*cursor) == Some(&'}') {
        *cursor += 1;
        return Ok(Json::Object(map));
    }
    loop {
        skip_whitespace(chars, cursor);
        let key = parse_string(chars, cursor)?;
        skip_whitespace(chars, cursor);
        if chars.get(*cursor) != Some(&':') {
            return Err(format!("expected ':' at offset {cursor}"));
        }
        *cursor += 1;
        map.insert(key, parse_value(chars, cursor)?);
        skip_whitespace(chars, cursor);
        match chars.get(*cursor) {
            Some(',') => *cursor += 1,
            Some('}') => {
                *cursor += 1;
                return Ok(Json::Object(map));
            }
            _ => return Err(format!("expected ',' or '}}' at offset {cursor}")),
        }
    }
}

fn parse_array(chars: &[char], cursor: &mut usize) -> Result<Json, String> {
    *cursor += 1;
    let mut items = Vec::new();
    skip_whitespace(chars, cursor);
    if chars.get(*cursor) == Some(&']') {
        *cursor += 1;
        return Ok(Json::Array(items));
    }
    loop {
        items.push(parse_value(chars, cursor)?);
        skip_whitespace(chars, cursor);
        match chars.get(*cursor) {
            Some(',') => *cursor += 1,
            Some(']') => {
                *cursor += 1;
                return Ok(Json::Array(items));
            }
            _ => return Err(format!("expected ',' or ']' at offset {cursor}")),
        }
    }
}

fn parse_string(chars: &[char], cursor: &mut usize) -> Result<String, String> {
    if chars.get(*cursor) != Some(&'"') {
        return Err(format!("expected string at offset {cursor}"));
    }
    *cursor += 1;
    let mut out = String::new();
    loop {
        let Some(&ch) = chars.get(*cursor) else {
            return Err("unterminated string".to_owned());
        };
        *cursor += 1;
        match ch {
            '"' => return Ok(out),
            '\\' => out.push(parse_escape(chars, cursor)?),
            c => out.push(c),
        }
    }
}

fn parse_escape(chars: &[char], cursor: &mut usize) -> Result<char, String> {
    let Some(&ch) = chars.get(*cursor) else {
        return Err("unterminated escape".to_owned());
    };
    *cursor += 1;
    match ch {
        '"' => Ok('"'),
        '\\' => Ok('\\'),
        '/' => Ok('/'),
        'b' => Ok('\u{8}'),
        'f' => Ok('\u{c}'),
        'n' => Ok('\n'),
        'r' => Ok('\r'),
        't' => Ok('\t'),
        'u' => parse_unicode_escape(chars, cursor),
        other => Err(format!("invalid escape \\{other}")),
    }
}

fn parse_unicode_escape(chars: &[char], cursor: &mut usize) -> Result<char, String> {
    let mut code = 0u32;
    for _ in 0..4 {
        let Some(&digit) = chars.get(*cursor) else {
            return Err("truncated \\u escape".to_owned());
        };
        code = code * 16 + digit.to_digit(16).ok_or("invalid \\u digit")?;
        *cursor += 1;
    }
    char::from_u32(code).ok_or_else(|| format!("invalid code point {code}"))
}

fn parse_number(chars: &[char], cursor: &mut usize) -> Result<Json, String> {
    let start = *cursor;
    while *cursor < chars.len() {
        let ch = chars[*cursor];
        if ch.is_ascii_digit() || matches!(ch, '+' | '-' | '.' | 'e' | 'E') {
            *cursor += 1;
        } else {
            break;
        }
    }
    let text: String = chars[start..*cursor].iter().collect();
    text.parse::<f64>()
        .map(Json::Number)
        .map_err(|_| format!("invalid number {text:?} at offset {start}"))
}
