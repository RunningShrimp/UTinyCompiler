use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn lex_punct(&mut self) -> Option<Token> {
        let start = self.pos;
        let b0 = self.peek()?;
        let b1 = self.peek_at(1);
        let b2 = self.peek_at(2);

        // 3-char operators
        let tri = match (b0, b1, b2) {
            (b'.', Some(b'.'), Some(b'.')) => Some(TokenKind::Ellipsis),
            (b'*', Some(b'*'), Some(b'=')) => Some(TokenKind::DoubleStarEq),
            (b'/', Some(b'/'), Some(b'=')) => Some(TokenKind::DoubleSlashEq),
            (b'<', Some(b'<'), Some(b'=')) => Some(TokenKind::LShiftEq),
            (b'>', Some(b'>'), Some(b'=')) => Some(TokenKind::RShiftEq),
            _ => None,
        };
        if let Some(kind) = tri {
            self.pos += 3;
            return Some(Token {
                kind,
                span: self.span(start, self.pos),
            });
        }

        // 2-char operators
        let two = match (b0, b1) {
            (b'*', Some(b'*')) => Some(TokenKind::DoubleStar),
            (b'/', Some(b'/')) => Some(TokenKind::DoubleSlash),
            (b'<', Some(b'<')) => Some(TokenKind::LShift),
            (b'>', Some(b'>')) => Some(TokenKind::RShift),
            (b'<', Some(b'=')) => Some(TokenKind::LtEq),
            (b'>', Some(b'=')) => Some(TokenKind::GtEq),
            (b'=', Some(b'=')) => Some(TokenKind::EqEq),
            (b'!', Some(b'=')) => Some(TokenKind::NotEq),
            (b':', Some(b'=')) => Some(TokenKind::ColonEqual),
            (b'-', Some(b'>')) => Some(TokenKind::Arrow),
            (b'+', Some(b'=')) => Some(TokenKind::PlusEq),
            (b'-', Some(b'=')) => Some(TokenKind::MinusEq),
            (b'*', Some(b'=')) => Some(TokenKind::StarEq),
            (b'/', Some(b'=')) => Some(TokenKind::SlashEq),
            (b'%', Some(b'=')) => Some(TokenKind::PercentEq),
            (b'@', Some(b'=')) => Some(TokenKind::AtEq),
            (b'&', Some(b'=')) => Some(TokenKind::AmpEq),
            (b'|', Some(b'=')) => Some(TokenKind::PipeEq),
            (b'^', Some(b'=')) => Some(TokenKind::CaretEq),
            _ => None,
        };
        if let Some(kind) = two {
            self.pos += 2;
            return Some(Token {
                kind,
                span: self.span(start, self.pos),
            });
        }

        // 1-char operators & delimiters
        let one = match b0 {
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'@' => Some(TokenKind::At),
            b'&' => Some(TokenKind::Amp),
            b'|' => Some(TokenKind::Pipe),
            b'^' => Some(TokenKind::Caret),
            b'~' => Some(TokenKind::Tilde),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'=' => Some(TokenKind::Assign),
            b',' => Some(TokenKind::Comma),
            b':' => Some(TokenKind::Colon),
            b'.' => Some(TokenKind::Dot),
            b';' => Some(TokenKind::Semi),
            b'(' => {
                self.paren_depth += 1;
                Some(TokenKind::LParen)
            }
            b')' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                Some(TokenKind::RParen)
            }
            b'[' => {
                self.paren_depth += 1;
                Some(TokenKind::LBracket)
            }
            b']' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                Some(TokenKind::RBracket)
            }
            b'{' => {
                self.paren_depth += 1;
                Some(TokenKind::LBrace)
            }
            b'}' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                Some(TokenKind::RBrace)
            }
            _ => None,
        }?;
        self.pos += 1;
        Some(Token {
            kind: one,
            span: self.span(start, self.pos),
        })
    }
}

const MAX_BIGINT_BITS: usize = 65_536;

pub(super) fn radix_to_decimal(digits: &str, base: u32) -> String {
    let mut acc = BigInt::zero();
    let b = BigInt::from_u64(u64::from(base));
    for ch in digits.chars() {
        let d = ch.to_digit(base).unwrap_or(0);
        acc = acc.mul(&b).add(&BigInt::from_u64(u64::from(d)));
        if acc.bit_len() > MAX_BIGINT_BITS {
            return "0".to_owned();
        }
    }
    acc.to_decimal()
}

/// Decodes a non-raw f-string literal chunk's escape sequences (`\n`, `\t`, `\\`, `\xHH`, `\uHHHH`, `\UHHHHHHHH`).
pub fn unescape_fstring_chunk(raw_chunk: &str, is_raw: bool) -> String {
    if is_raw {
        return raw_chunk.to_owned();
    }
    let mut out = String::new();
    let bytes = raw_chunk.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'\n' => i += 1,
                b'\r' => {
                    i += if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                        2
                    } else {
                        1
                    };
                }
                b'\\' => {
                    out.push('\\');
                    i += 1;
                }
                b'\'' => {
                    out.push('\'');
                    i += 1;
                }
                b'"' => {
                    out.push('"');
                    i += 1;
                }
                b'n' => {
                    out.push('\n');
                    i += 1;
                }
                b'r' => {
                    out.push('\r');
                    i += 1;
                }
                b't' => {
                    out.push('\t');
                    i += 1;
                }
                b'a' => {
                    out.push('\x07');
                    i += 1;
                }
                b'b' => {
                    out.push('\x08');
                    i += 1;
                }
                b'f' => {
                    out.push('\x0C');
                    i += 1;
                }
                b'v' => {
                    out.push('\x0B');
                    i += 1;
                }
                b'x' if i + 3 <= bytes.len() => {
                    if let Ok(v) = u32::from_str_radix(&raw_chunk[i + 1..i + 3], 16) {
                        if let Some(ch) = char::from_u32(v) {
                            out.push(ch);
                        }
                        i += 3;
                    } else {
                        out.push('\\');
                        out.push('x');
                        i += 1;
                    }
                }
                b'u' if i + 5 <= bytes.len() => {
                    if let Ok(v) = u32::from_str_radix(&raw_chunk[i + 1..i + 5], 16) {
                        if let Some(ch) = char::from_u32(v) {
                            out.push(ch);
                        }
                        i += 5;
                    } else {
                        out.push('\\');
                        out.push('u');
                        i += 1;
                    }
                }
                b'U' if i + 9 <= bytes.len() => {
                    if let Ok(v) = u32::from_str_radix(&raw_chunk[i + 1..i + 9], 16) {
                        if let Some(ch) = char::from_u32(v) {
                            out.push(ch);
                        }
                        i += 9;
                    } else {
                        out.push('\\');
                        out.push('U');
                        i += 1;
                    }
                }
                _ => {
                    out.push('\\');
                    let ch = raw_chunk[i..].chars().next().unwrap_or('\0');
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        } else {
            let ch = raw_chunk[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::radix_to_decimal;

    #[test]
    fn radix_to_decimal_converts_hex_octal_binary_and_enforces_bit_budget() {
        assert_eq!(radix_to_decimal("ff", 16), "255");
        assert_eq!(radix_to_decimal("DEADBEEF", 16), "3735928559");
        assert_eq!(radix_to_decimal("755", 8), "493");
        assert_eq!(radix_to_decimal("101010", 2), "42");
        assert_eq!(radix_to_decimal("0", 2), "0");

        // Exactly 65,536 bits (16,384 hex 'f' digits) stays within budget.
        let max_hex = "f".repeat(16_384);
        let dec = radix_to_decimal(&max_hex, 16);
        assert_ne!(dec, "0");
        assert!(dec.len() == 19_729);

        // 65,537 bits overflows MAX_BIGINT_BITS and returns "0".
        let over_hex = format!("1{}", "0".repeat(16_384));
        assert_eq!(radix_to_decimal(&over_hex, 16), "0");
    }
}
