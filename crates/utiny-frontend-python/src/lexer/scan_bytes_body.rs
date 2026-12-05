use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn scan_bytes_body(
        &mut self,
        lit_start: usize,
        quote: u8,
        triple: bool,
        raw: bool,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if !triple && (b == b'\n' || b == b'\r') {
                self.err_lex(
                    lit_start,
                    self.pos,
                    "unterminated bytes literal",
                    "close the bytes literal with a matching quote",
                );
                return out;
            }
            if b >= 0x80 {
                let start = self.pos;
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                self.pos += ch.len_utf8();
                self.err_lex(
                    start,
                    self.pos,
                    "bytes literal can only contain ASCII literal characters",
                    "use `\\xHH` escapes for non-ASCII bytes",
                );
                continue;
            }
            if b == quote {
                if triple {
                    if self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                        self.pos += 3;
                        return out;
                    }
                    out.push(quote);
                    self.pos += 1;
                    continue;
                } else {
                    self.pos += 1;
                    return out;
                }
            }
            if b == b'\\' {
                if raw {
                    out.push(b'\\');
                    self.pos += 1;
                    if let Some(nb) = self.peek() {
                        out.push(nb);
                        self.pos += 1;
                    }
                    continue;
                }
                let esc_start = self.pos;
                self.pos += 1;
                let Some(esc) = self.peek() else {
                    break;
                };
                match esc {
                    b'\n' => self.pos += 1,
                    b'\r' => self.pos += if self.peek_at(1) == Some(b'\n') { 2 } else { 1 },
                    b'\\' => {
                        out.push(b'\\');
                        self.pos += 1;
                    }
                    b'\'' => {
                        out.push(b'\'');
                        self.pos += 1;
                    }
                    b'"' => {
                        out.push(b'"');
                        self.pos += 1;
                    }
                    b'a' => {
                        out.push(0x07);
                        self.pos += 1;
                    }
                    b'b' => {
                        out.push(0x08);
                        self.pos += 1;
                    }
                    b'f' => {
                        out.push(0x0C);
                        self.pos += 1;
                    }
                    b'n' => {
                        out.push(b'\n');
                        self.pos += 1;
                    }
                    b'r' => {
                        out.push(b'\r');
                        self.pos += 1;
                    }
                    b't' => {
                        out.push(b'\t');
                        self.pos += 1;
                    }
                    b'v' => {
                        out.push(0x0B);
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
                        out.push((val & 0xFF) as u8);
                    }
                    b'x' => {
                        self.pos += 1;
                        if let Some(v) = self.read_hex_digits(2) {
                            out.push(v as u8);
                        } else {
                            self.err_lex(
                                esc_start,
                                self.pos,
                                "invalid \\xXX hex escape sequence in bytes literal",
                                "provide two hexadecimal digits after `\\x`",
                            );
                        }
                    }
                    other => {
                        out.push(b'\\');
                        out.push(other);
                        self.pos += 1;
                    }
                }
                continue;
            }
            if b == b'\r' {
                out.push(b'\n');
                self.pos += if self.peek_at(1) == Some(b'\n') { 2 } else { 1 };
                continue;
            }
            out.push(b);
            self.pos += 1;
        }
        self.err_lex(
            lit_start,
            self.pos,
            "unterminated bytes literal",
            "close the bytes literal with matching quotes",
        );
        out
    }

    pub(super) fn read_hex_digits(&mut self, count: usize) -> Option<u32> {
        let mut val = 0u32;
        for _ in 0..count {
            let b = self.peek()?;
            let d = match b {
                b'0'..=b'9' => u32::from(b - b'0'),
                b'a'..=b'f' => u32::from(b - b'a') + 10,
                b'A'..=b'F' => u32::from(b - b'A') + 10,
                _ => return None,
            };
            val = (val << 4) | d;
            self.pos += 1;
        }
        Some(val)
    }
}
