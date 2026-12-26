//! Zero-copy UTF-8 source scanner for lexers and preprocessors.

use utiny_base::diagnostic::SourceSpan;

/// Returned when a `/* ... */` block comment reaches EOF without a closing `*/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnterminatedComment;

/// Deterministic zero-copy cursor over a UTF-8 source buffer.
#[derive(Debug, Clone, Copy)]
pub struct ByteCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    pub fn remaining(&self) -> &'a str {
        &self.src[self.pos..]
    }

    pub fn peek(&self) -> Option<char> {
        self.remaining().chars().next()
    }

    pub fn peek_nth(&self, n: usize) -> Option<char> {
        self.remaining().chars().nth(n)
    }

    pub fn starts_with(&self, prefix: &str) -> bool {
        self.remaining().starts_with(prefix)
    }

    pub fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    pub fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    pub fn eat_str(&mut self, expected: &str) -> bool {
        if self.starts_with(expected) {
            self.pos += expected.len();
            true
        } else {
            false
        }
    }

    pub fn eat_while(&mut self, mut pred: impl FnMut(char) -> bool) -> &'a str {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if pred(ch) {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        &self.src[start..self.pos]
    }

    pub fn skip_horizontal_ws(&mut self) {
        let _ = self.eat_while(|c| matches!(c, ' ' | '\t' | '\x0c' | '\x0b'));
    }

    /// Consumes a `// ...` comment up to (not including) `\n` or EOF.
    /// Returns `true` if a line comment was consumed.
    pub fn skip_line_comment(&mut self) -> bool {
        if !self.eat_str("//") {
            return false;
        }
        let _ = self.eat_while(|c| c != '\n');
        true
    }

    /// Consumes a `/* ... */` block comment.
    /// Returns `Ok(true)` if consumed, `Ok(false)` if not positioned at `/*`,
    /// or `Err(UnterminatedComment)` if EOF was reached before the closing `*/`.
    pub fn skip_c_block_comment(&mut self) -> Result<bool, UnterminatedComment> {
        if !self.eat_str("/*") {
            return Ok(false);
        }
        while !self.is_eof() {
            if self.eat_str("*/") {
                return Ok(true);
            }
            let _ = self.bump();
        }
        Err(UnterminatedComment)
    }

    /// Scans a C-family identifier (`[A-Za-z_$][A-Za-z0-9_$]*`).
    pub fn scan_c_ident(&mut self) -> Option<&'a str> {
        let first = self.peek()?;
        if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
            return None;
        }
        let start = self.pos;
        self.pos += first.len_utf8();
        let _ = self.eat_while(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        Some(&self.src[start..self.pos])
    }

    /// Decodes a C-style escape sequence immediately after a leading `\`.
    /// Restores the cursor position whenever `None` is returned.
    pub fn unescape_c_char(&mut self) -> Option<char> {
        let saved = self.pos;
        let esc = self.bump()?;
        let parsed = match esc {
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            'a' => Some('\x07'),
            'b' => Some('\x08'),
            'f' => Some('\x0c'),
            'v' => Some('\x0b'),
            '?' => Some('?'),
            'x' => {
                let mut val: u32 = 0;
                let mut count = 0;
                let mut overflow = false;
                while let Some(c) = self.peek() {
                    if let Some(d) = c.to_digit(16) {
                        match val.checked_mul(16).and_then(|v| v.checked_add(d)) {
                            Some(next) => val = next,
                            None => {
                                overflow = true;
                                break;
                            }
                        }
                        let _ = self.bump();
                        count += 1;
                    } else {
                        break;
                    }
                }
                if overflow || count == 0 {
                    None
                } else {
                    char::from_u32(val)
                }
            }
            d if matches!(d, '0'..='7') => {
                let mut val = d.to_digit(8)?;
                for _ in 0..2 {
                    if let Some(next) = self.peek().and_then(|c| c.to_digit(8)) {
                        val = val * 8 + next;
                        let _ = self.bump();
                    } else {
                        break;
                    }
                }
                if val > 0xFF {
                    None
                } else {
                    char::from_u32(val)
                }
            }
            _ => None,
        };
        if parsed.is_none() {
            self.pos = saved;
        }
        parsed
    }

    pub fn span_from(&self, file: impl Into<String>, start: usize) -> SourceSpan {
        SourceSpan {
            file: file.into(),
            start,
            end: self.pos,
        }
    }
}
