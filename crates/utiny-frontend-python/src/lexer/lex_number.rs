use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn lex_number(&mut self) -> Token {
        let start = self.pos;
        if self.peek() == Some(b'0') {
            if let Some(prefix) = self.peek_at(1) {
                let radix = match prefix {
                    b'x' | b'X' => Some(16u32),
                    b'b' | b'B' => Some(2u32),
                    b'o' | b'O' => Some(8u32),
                    _ => None,
                };
                if let Some(base) = radix {
                    self.pos += 2;
                    let dig_start = self.pos;
                    while let Some(b) = self.peek() {
                        if b.is_ascii_alphanumeric() || b == b'_' {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    let raw = &self.src[dig_start..self.pos];
                    let cleaned: String = raw.chars().filter(|&c| c != '_').collect();
                    let bad_under = raw.is_empty()
                        || raw.ends_with('_')
                        || raw.contains("__")
                        || cleaned.is_empty();
                    if bad_under || !cleaned.chars().all(|c| c.is_digit(base)) {
                        self.err_lex(
                            start,
                            self.pos,
                            format!("invalid base-{base} integer literal `{}`", &self.src[start..self.pos]),
                            "use valid digits for the selected radix and avoid trailing or double underscores",
                        );
                        return Token {
                            kind: TokenKind::Int("0".to_owned()),
                            span: self.span(start, self.pos),
                        };
                    }
                    let dec = radix_to_decimal(&cleaned, base);
                    return Token {
                        kind: TokenKind::Int(dec),
                        span: self.span(start, self.pos),
                    };
                }
            }
        }

        let mut is_float = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }

        if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
            is_float = true;
            self.pos += 1;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.pos == exp_start {
                self.err_lex(
                    start,
                    self.pos,
                    format!("invalid float exponent in `{}`", &self.src[start..self.pos]),
                    "provide digits after the exponent marker `e`/`E`",
                );
                return Token {
                    kind: TokenKind::Float(0.0),
                    span: self.span(start, self.pos),
                };
            }
        }

        let is_imag = matches!(self.peek(), Some(b'j' | b'J'));
        if is_imag {
            self.pos += 1;
        }

        let raw = &self.src[start..self.pos];
        let core = if is_imag { &raw[..raw.len() - 1] } else { raw };
        if core.ends_with('_') || core.contains("__") {
            self.err_lex(
                start,
                self.pos,
                format!("invalid numeric literal `{raw}`"),
                "underscores may only appear between digits",
            );
            return Token {
                kind: if is_imag {
                    TokenKind::Imag(0.0)
                } else if is_float {
                    TokenKind::Float(0.0)
                } else {
                    TokenKind::Int("0".to_owned())
                },
                span: self.span(start, self.pos),
            };
        }

        let cleaned: String = core.chars().filter(|&c| c != '_').collect();
        if is_imag {
            let val = cleaned.parse::<f64>().unwrap_or(0.0);
            return Token {
                kind: TokenKind::Imag(val),
                span: self.span(start, self.pos),
            };
        }
        if is_float {
            let val = cleaned.parse::<f64>().unwrap_or_else(|_| {
                self.err_lex(
                    start,
                    self.pos,
                    format!("invalid float literal `{raw}`"),
                    "write a valid floating-point literal",
                );
                0.0
            });
            return Token {
                kind: TokenKind::Float(val),
                span: self.span(start, self.pos),
            };
        }

        // Reject Python-illegal leading zeros like `01` (allow `0`, `00`, `0_0`)
        if cleaned.len() > 1 && cleaned.starts_with('0') && cleaned.bytes().any(|b| b != b'0') {
            self.err_lex(
                start,
                self.pos,
                format!("leading zeros in decimal integer literals are not permitted: `{raw}`"),
                "use `0o` prefix for octal integers or remove leading zeros",
            );
        }
        let stripped = cleaned.trim_start_matches('0');
        let canonical = if stripped.is_empty() {
            "0".to_owned()
        } else {
            stripped.to_owned()
        };
        Token {
            kind: TokenKind::Int(canonical),
            span: self.span(start, self.pos),
        }
    }

    pub(super) fn lex_ident(&mut self) -> Token {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
            if ch == '_' || ch.is_alphanumeric() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        let word = &self.src[start..self.pos];
        let kind = match word {
            "False" => TokenKind::False,
            "None" => TokenKind::None,
            "True" => TokenKind::True,
            "and" => TokenKind::And,
            "as" => TokenKind::As,
            "assert" => TokenKind::Assert,
            "async" => TokenKind::Async,
            "await" => TokenKind::Await,
            "break" => TokenKind::Break,
            "class" => TokenKind::Class,
            "continue" => TokenKind::Continue,
            "def" => TokenKind::Def,
            "del" => TokenKind::Del,
            "elif" => TokenKind::Elif,
            "else" => TokenKind::Else,
            "except" => TokenKind::Except,
            "finally" => TokenKind::Finally,
            "for" => TokenKind::For,
            "from" => TokenKind::From,
            "global" => TokenKind::Global,
            "if" => TokenKind::If,
            "import" => TokenKind::Import,
            "in" => TokenKind::In,
            "is" => TokenKind::Is,
            "lambda" => TokenKind::Lambda,
            "nonlocal" => TokenKind::Nonlocal,
            "not" => TokenKind::Not,
            "or" => TokenKind::Or,
            "pass" => TokenKind::Pass,
            "raise" => TokenKind::Raise,
            "return" => TokenKind::Return,
            "try" => TokenKind::Try,
            "while" => TokenKind::While,
            "with" => TokenKind::With,
            "yield" => TokenKind::Yield,
            _ => TokenKind::Ident(word.to_owned()),
        };
        Token {
            kind,
            span: self.span(start, self.pos),
        }
    }
}
