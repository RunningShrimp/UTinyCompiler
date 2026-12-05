use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn scan_str_body(
        &mut self,
        lit_start: usize,
        quote: u8,
        triple: bool,
        raw: bool,
    ) -> String {
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if !triple && (b == b'\n' || b == b'\r') {
                self.err_lex(
                    lit_start,
                    self.pos,
                    "unterminated string literal",
                    "close the string literal with a matching quote before the end of line",
                );
                return out;
            }
            if b == quote {
                if triple {
                    if self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                        self.pos += 3;
                        return out;
                    }
                    out.push(quote as char);
                    self.pos += 1;
                    continue;
                } else {
                    self.pos += 1;
                    return out;
                }
            }
            if b == b'\\' {
                if raw {
                    out.push('\\');
                    self.pos += 1;
                    if let Some(next_ch) = self.src[self.pos..].chars().next() {
                        out.push(next_ch);
                        self.pos += next_ch.len_utf8();
                    }
                    continue;
                }
                let esc_start = self.pos;
                self.pos += 1;
                let Some(esc) = self.peek() else {
                    break;
                };
                match esc {
                    b'\n' => {
                        self.pos += 1;
                    }
                    b'\r' => {
                        self.pos += if self.peek_at(1) == Some(b'\n') { 2 } else { 1 };
                    }
                    b'\\' => {
                        out.push('\\');
                        self.pos += 1;
                    }
                    b'\'' => {
                        out.push('\'');
                        self.pos += 1;
                    }
                    b'"' => {
                        out.push('"');
                        self.pos += 1;
                    }
                    b'a' => {
                        out.push('\x07');
                        self.pos += 1;
                    }
                    b'b' => {
                        out.push('\x08');
                        self.pos += 1;
                    }
                    b'f' => {
                        out.push('\x0C');
                        self.pos += 1;
                    }
                    b'n' => {
                        out.push('\n');
                        self.pos += 1;
                    }
                    b'r' => {
                        out.push('\r');
                        self.pos += 1;
                    }
                    b't' => {
                        out.push('\t');
                        self.pos += 1;
                    }
                    b'v' => {
                        out.push('\x0B');
                        self.pos += 1;
                    }
                    b'0'..=b'7' => {
                        let mut val = 0u32;
                        let mut count = 0;
                        while count < 3 {
                            if let Some(d @ b'0'..=b'7') = self.peek() {
                                val = val * 8 + u32::from(d - b'0');
                                self.pos += 1;
                                count += 1;
                            } else {
                                break;
                            }
                        }
                        if let Some(ch) = char::from_u32(val & 0xFF) {
                            out.push(ch);
                        }
                    }
                    b'x' => {
                        self.pos += 1;
                        if let Some(v) = self.read_hex_digits(2) {
                            if let Some(ch) = char::from_u32(v) {
                                out.push(ch);
                            }
                        } else {
                            self.err_lex(
                                esc_start,
                                self.pos,
                                "invalid \\xXX hex escape sequence",
                                "provide two hexadecimal digits after `\\x`",
                            );
                        }
                    }
                    b'u' => {
                        self.pos += 1;
                        if let Some(v) = self.read_hex_digits(4) {
                            if let Some(ch) = char::from_u32(v) {
                                out.push(ch);
                            } else {
                                self.err_lex(
                                    esc_start,
                                    self.pos,
                                    "invalid Unicode scalar value in \\uXXXX escape",
                                    "use a valid Unicode scalar code point",
                                );
                            }
                        } else {
                            self.err_lex(
                                esc_start,
                                self.pos,
                                "invalid \\uXXXX Unicode escape sequence",
                                "provide four hexadecimal digits after `\\u`",
                            );
                        }
                    }
                    b'U' => {
                        self.pos += 1;
                        if let Some(v) = self.read_hex_digits(8) {
                            if let Some(ch) = char::from_u32(v) {
                                out.push(ch);
                            } else {
                                self.err_lex(
                                    esc_start,
                                    self.pos,
                                    "invalid Unicode scalar value in \\UXXXXXXXX escape",
                                    "use a valid Unicode scalar code point",
                                );
                            }
                        } else {
                            self.err_lex(
                                esc_start,
                                self.pos,
                                "invalid \\UXXXXXXXX Unicode escape sequence",
                                "provide eight hexadecimal digits after `\\U`",
                            );
                        }
                    }
                    _ => {
                        out.push('\\');
                        let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                        out.push(ch);
                        self.pos += ch.len_utf8();
                    }
                }
                continue;
            }
            if b == b'\r' {
                out.push('\n');
                self.pos += if self.peek_at(1) == Some(b'\n') { 2 } else { 1 };
                continue;
            }
            let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        self.err_lex(
            lit_start,
            self.pos,
            "unterminated string literal",
            "close the string literal with matching quotes",
        );
        out
    }
}
