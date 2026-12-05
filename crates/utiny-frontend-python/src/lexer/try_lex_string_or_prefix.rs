use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn try_lex_string_or_prefix(&mut self) -> Option<Token> {
        let start = self.pos;
        let b0 = self.peek()?;
        let (prefix_len, raw, is_bytes, is_fstr) = if b0 == b'\'' || b0 == b'"' {
            (0, false, false, false)
        } else {
            let b1 = self.peek_at(1)?;
            if b1 == b'\'' || b1 == b'"' {
                match b0.to_ascii_lowercase() {
                    b'r' => (1, true, false, false),
                    b'b' => (1, false, true, false),
                    b'f' => (1, false, false, true),
                    b'u' => (1, false, false, false),
                    _ => return None,
                }
            } else {
                let b2 = self.peek_at(2)?;
                if b2 == b'\'' || b2 == b'"' {
                    match (b0.to_ascii_lowercase(), b1.to_ascii_lowercase()) {
                        (b'r', b'b') | (b'b', b'r') => (2, true, true, false),
                        (b'r', b'f') | (b'f', b'r') => (2, true, false, true),
                        _ => return None,
                    }
                } else {
                    return None;
                }
            }
        };

        self.pos += prefix_len;
        let quote = self.peek()?;
        let triple = self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote);
        self.pos += if triple { 3 } else { 1 };
        let body_start = self.pos;

        if is_fstr {
            let content = self.scan_fstring_body(start, quote, triple, raw);
            return Some(Token {
                kind: TokenKind::FString {
                    raw,
                    content,
                    body_offset: self.base_offset + body_start,
                },
                span: self.span(start, self.pos),
            });
        }

        if is_bytes {
            let bytes = self.scan_bytes_body(start, quote, triple, raw);
            return Some(Token {
                kind: TokenKind::Bytes(bytes),
                span: self.span(start, self.pos),
            });
        }

        let s = self.scan_str_body(start, quote, triple, raw);
        Some(Token {
            kind: TokenKind::Str(s),
            span: self.span(start, self.pos),
        })
    }

    fn scan_fstring_body(
        &mut self,
        lit_start: usize,
        quote: u8,
        triple: bool,
        raw: bool,
    ) -> String {
        let body_start = self.pos;
        let mut brace_depth = 0usize;
        let mut nested_quote: Option<(u8, bool)> = None;

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if let Some((nq, ntriple)) = nested_quote {
                if b == b'\\' && self.pos + 1 < self.bytes.len() {
                    self.pos += 2;
                    continue;
                }
                if b == nq {
                    if ntriple {
                        if self.peek_at(1) == Some(nq) && self.peek_at(2) == Some(nq) {
                            self.pos += 3;
                            nested_quote = None;
                            continue;
                        }
                    } else {
                        self.pos += 1;
                        nested_quote = None;
                        continue;
                    }
                }
                self.pos += 1;
                continue;
            }

            if brace_depth == 0 {
                if b == b'\\' && self.pos + 1 < self.bytes.len() {
                    self.pos += 2;
                    continue;
                }
                if !triple && (b == b'\n' || b == b'\r') {
                    let body = self.src[body_start..self.pos].to_owned();
                    self.err_lex(
                        lit_start,
                        self.pos,
                        "unterminated f-string literal",
                        "close the f-string with a matching quote",
                    );
                    return body;
                }
                if b == quote {
                    if triple {
                        if self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                            let body = self.src[body_start..self.pos].to_owned();
                            self.pos += 3;
                            return body;
                        }
                    } else {
                        let body = self.src[body_start..self.pos].to_owned();
                        self.pos += 1;
                        return body;
                    }
                }
                if b == b'{' {
                    if self.peek_at(1) == Some(b'{') {
                        self.pos += 2;
                        continue;
                    }
                    brace_depth += 1;
                    self.pos += 1;
                    continue;
                }
                if b == b'}' && self.peek_at(1) == Some(b'}') {
                    self.pos += 2;
                    continue;
                }
                self.pos += 1;
            } else {
                // Inside `{...}` expression
                if b == b'{' {
                    brace_depth += 1;
                    self.pos += 1;
                } else if b == b'}' {
                    brace_depth -= 1;
                    self.pos += 1;
                } else if b == b'\'' || b == b'"' {
                    let nt = self.peek_at(1) == Some(b) && self.peek_at(2) == Some(b);
                    self.pos += if nt { 3 } else { 1 };
                    nested_quote = Some((b, nt));
                } else if b == b'#' {
                    while self.pos < self.bytes.len()
                        && self.bytes[self.pos] != b'\n'
                        && self.bytes[self.pos] != b'\r'
                    {
                        self.pos += 1;
                    }
                } else if !raw && b == b'\\' && self.pos + 1 < self.bytes.len() {
                    self.pos += 2;
                } else {
                    self.pos += 1;
                }
            }
        }
        let body = self.src[body_start..self.pos].to_owned();
        self.err_lex(
            lit_start,
            self.pos,
            "unterminated f-string literal",
            "close the f-string with a matching quote",
        );
        body
    }
}
