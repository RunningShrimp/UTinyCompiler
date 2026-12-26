//! Python 3.12+ indentation-sensitive lexer (`SPEC-PY-001 AC-PY-02`).

use super::ast::Span;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::BigInt;

// --- lex_number ---
impl<'a> Lexer<'a> {
    fn lex_number(&mut self) -> Token {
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

    fn lex_ident(&mut self) -> Token {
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

// --- lex_punct ---
impl<'a> Lexer<'a> {
    fn lex_punct(&mut self) -> Option<Token> {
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

fn radix_to_decimal(digits: &str, base: u32) -> String {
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
mod lex_punct_tests {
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

// --- run ---
impl<'a> Lexer<'a> {
    fn run(&mut self) {
        // Skip optional UTF-8 BOM
        if self.bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            self.pos = 3;
        }
        while self.pos < self.bytes.len() {
            if self.at_line_start && self.paren_depth == 0 {
                self.handle_line_start();
                if self.pos >= self.bytes.len() {
                    break;
                }
            }

            let Some(b) = self.peek() else {
                break;
            };

            // Horizontal whitespace
            if b == b' ' || b == b'\t' || b == 0x0C {
                self.pos += 1;
                continue;
            }

            // Comment
            if b == b'#' {
                while let Some(c) = self.peek() {
                    if c == b'\n' || c == b'\r' {
                        break;
                    }
                    self.pos += 1;
                }
                continue;
            }

            // Explicit line continuation `\`
            if b == b'\\' {
                let start = self.pos;
                self.pos += 1;
                // Skip optional spaces before newline? Standard Python requires immediate newline.
                if self.peek() == Some(b'\r') {
                    self.pos += 1;
                }
                if self.peek() == Some(b'\n') {
                    self.pos += 1;
                    continue;
                }
                self.err_lex(
                    start,
                    self.pos,
                    "unexpected character after line continuation character",
                    "remove trailing characters after `\\` or enclose the expression in parentheses",
                );
                continue;
            }

            // Newline
            if b == b'\n' || b == b'\r' {
                let start = self.pos;
                if b == b'\r' && self.peek_at(1) == Some(b'\n') {
                    self.pos += 2;
                } else {
                    self.pos += 1;
                }
                if self.paren_depth == 0 {
                    if self.emitted_on_line {
                        self.tokens.push(Token {
                            kind: TokenKind::Newline,
                            span: self.span(start, self.pos),
                        });
                    }
                    self.at_line_start = true;
                    self.emitted_on_line = false;
                }
                continue;
            }

            // Check string literal with optional prefix (r, b, f, u, rf, fr, rb, br)
            if let Some(tok) = self.try_lex_string_or_prefix() {
                self.tokens.push(tok);
                self.emitted_on_line = true;
                continue;
            }

            // Numbers (digit or `.digit`)
            if b.is_ascii_digit()
                || (b == b'.' && self.peek_at(1).is_some_and(|n| n.is_ascii_digit()))
            {
                let tok = self.lex_number();
                self.tokens.push(tok);
                self.emitted_on_line = true;
                continue;
            }

            // Identifier / Keyword (ASCII or UTF-8)
            if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                if ch == '_' || ch.is_alphabetic() {
                    let tok = self.lex_ident();
                    self.tokens.push(tok);
                    self.emitted_on_line = true;
                    continue;
                }
            }

            // Operators and delimiters
            if let Some(tok) = self.lex_punct() {
                self.tokens.push(tok);
                self.emitted_on_line = true;
                continue;
            }

            // Unknown character recovery
            let start = self.pos;
            let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
            self.pos += ch.len_utf8().max(1);
            self.err_lex(
                start,
                self.pos,
                format!("unexpected character `{ch}`"),
                "remove or escape the unexpected character",
            );
        }

        if self.emitted_on_line && self.paren_depth == 0 {
            self.tokens.push(Token {
                kind: TokenKind::Newline,
                span: self.span(self.pos, self.pos),
            });
        }
        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.indent_spans.pop();
            self.tokens.push(Token {
                kind: TokenKind::Dedent,
                span: self.span(self.pos, self.pos),
            });
        }
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            span: self.span(self.pos, self.pos),
        });
    }

    fn handle_line_start(&mut self) {
        // Process consecutive blank / comment-only lines inside this call so that
        // INDENT/DEDENT tokens are always emitted BEFORE the next significant token.
        let (line_start, spaces, tabs, col) = loop {
            let line_start = self.pos;
            let mut spaces = 0usize;
            let mut tabs = 0usize;
            let mut col = 0usize;

            while let Some(b) = self.peek() {
                match b {
                    b' ' => {
                        spaces += 1;
                        col += 1;
                        self.pos += 1;
                    }
                    b'\t' => {
                        tabs += 1;
                        col += 8 - (col % 8);
                        self.pos += 1;
                    }
                    0x0C => {
                        col = 0;
                        self.pos += 1;
                    }
                    _ => break,
                }
            }

            // Blank line or comment-only line -> ignore indentation
            match self.peek() {
                None => {
                    self.at_line_start = false;
                    return;
                }
                Some(b'\n') => {
                    self.pos += 1;
                    continue;
                }
                Some(b'\r') => {
                    self.pos += if self.peek_at(1) == Some(b'\n') { 2 } else { 1 };
                    continue;
                }
                Some(b'#') => {
                    while let Some(c) = self.peek() {
                        if c == b'\n' || c == b'\r' {
                            break;
                        }
                        self.pos += 1;
                    }
                    if self.peek() == Some(b'\r') {
                        self.pos += 1;
                    }
                    if self.peek() == Some(b'\n') {
                        self.pos += 1;
                    }
                    continue;
                }
                _ => {}
            }
            break (line_start, spaces, tabs, col);
        };

        self.at_line_start = false;
        let indent_end = self.pos;
        let prev_span = self.indent_spans.last().cloned();

        // Check mixed tabs & spaces on the same line or across the file
        if spaces > 0 && tabs > 0 {
            self.err_indent(
                line_start,
                indent_end,
                "inconsistent use of tabs and spaces in indentation",
                prev_span.clone(),
            );
        } else if spaces > 0 {
            if let Some(IndentStyle::Tabs) = self.indent_style {
                self.err_indent(
                    line_start,
                    indent_end,
                    "inconsistent use of tabs and spaces in indentation",
                    prev_span.clone(),
                );
            } else {
                self.indent_style = Some(IndentStyle::Spaces);
            }
        } else if tabs > 0 {
            if let Some(IndentStyle::Spaces) = self.indent_style {
                self.err_indent(
                    line_start,
                    indent_end,
                    "inconsistent use of tabs and spaces in indentation",
                    prev_span.clone(),
                );
            } else {
                self.indent_style = Some(IndentStyle::Tabs);
            }
        }

        let current = *self.indent_stack.last().unwrap_or(&0);
        if col > current {
            self.indent_stack.push(col);
            self.indent_spans.push(self.span(line_start, indent_end));
            self.tokens.push(Token {
                kind: TokenKind::Indent,
                span: self.span(line_start, indent_end),
            });
        } else if col < current {
            while let Some(&top) = self.indent_stack.last() {
                if top <= col {
                    break;
                }
                self.indent_stack.pop();
                self.indent_spans.pop();
                self.tokens.push(Token {
                    kind: TokenKind::Dedent,
                    span: self.span(line_start, indent_end),
                });
            }
            if *self.indent_stack.last().unwrap_or(&0) != col {
                let rel = self.indent_spans.last().cloned();
                self.err_indent(
                    line_start,
                    indent_end,
                    "unindent does not match any outer indentation level",
                    rel,
                );
            }
        }
    }
}

// --- scan_bytes_body ---
impl<'a> Lexer<'a> {
    fn scan_bytes_body(&mut self, lit_start: usize, quote: u8, triple: bool, raw: bool) -> Vec<u8> {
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

    fn read_hex_digits(&mut self, count: usize) -> Option<u32> {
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

// --- scan_str_body ---
impl<'a> Lexer<'a> {
    fn scan_str_body(&mut self, lit_start: usize, quote: u8, triple: bool, raw: bool) -> String {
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

// --- token_kind ---
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Structural
    Newline,
    Indent,
    Dedent,
    Eof,

    // Identifiers & Literals
    Ident(String),
    Int(String), // canonical decimal string (arbitrary precision)
    Float(f64),
    Imag(f64),
    Str(String),
    Bytes(Vec<u8>),
    /// Raw f-string body (excluding outer quotes) with byte offset of body start.
    FString {
        raw: bool,
        content: String,
        body_offset: usize,
    },

    // Keywords
    False,
    None,
    True,
    And,
    As,
    Assert,
    Async,
    Await,
    Break,
    Class,
    Continue,
    Def,
    Del,
    Elif,
    Else,
    Except,
    Finally,
    For,
    From,
    Global,
    If,
    Import,
    In,
    Is,
    Lambda,
    Nonlocal,
    Not,
    Or,
    Pass,
    Raise,
    Return,
    Try,
    While,
    With,
    Yield,

    // Operators & Delimiters
    Plus,
    Minus,
    Star,
    DoubleStar,
    Slash,
    DoubleSlash,
    Percent,
    At,
    LShift,
    RShift,
    Amp,
    Pipe,
    Caret,
    Tilde,
    ColonEqual,
    Lt,
    Gt,
    LtEq,
    GtEq,
    EqEq,
    NotEq,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Ellipsis,
    Semi,
    Assign,
    Arrow,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    DoubleSlashEq,
    PercentEq,
    AtEq,
    AmpEq,
    PipeEq,
    CaretEq,
    RShiftEq,
    LShiftEq,
    DoubleStarEq,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndentStyle {
    Spaces,
    Tabs,
}

// The indent-span stack is seeded with one dummy span; `vec![range]` trips
// clippy's single-range heuristic even though the range is not collected.
#[allow(clippy::single_range_in_vec_init)]
pub fn lex(file: &str, src: &str, bag: &mut DiagnosticBag) -> Vec<Token> {
    let mut lexer = Lexer {
        file,
        src,
        bytes: src.as_bytes(),
        pos: 0,
        paren_depth: 0,
        indent_stack: vec![0],
        indent_spans: vec![0..0],
        indent_style: None,
        at_line_start: true,
        emitted_on_line: false,
        tokens: Vec::new(),
        bag,
        base_offset: 0,
    };
    lexer.run();
    lexer.tokens
}

/// Lexes an expression fragment inside an f-string `{...}` with exact source byte offsets.
#[allow(clippy::single_range_in_vec_init)]
pub fn lex_fragment(
    file: &str,
    src: &str,
    base_offset: usize,
    bag: &mut DiagnosticBag,
) -> Vec<Token> {
    let mut lexer = Lexer {
        file,
        src,
        bytes: src.as_bytes(),
        pos: 0,
        paren_depth: 1, // suppress indentation/newlines inside f-string expr
        indent_stack: vec![0],
        indent_spans: vec![base_offset..base_offset],
        indent_style: None,
        at_line_start: false,
        emitted_on_line: true,
        tokens: Vec::new(),
        bag,
        base_offset,
    };
    lexer.run();
    lexer.tokens
}

struct Lexer<'a> {
    file: &'a str,
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    paren_depth: usize,
    indent_stack: Vec<usize>,
    indent_spans: Vec<Span>,
    indent_style: Option<IndentStyle>,
    at_line_start: bool,
    emitted_on_line: bool,
    tokens: Vec<Token>,
    bag: &'a mut DiagnosticBag,
    base_offset: usize,
}

impl<'a> Lexer<'a> {
    fn span(&self, start: usize, end: usize) -> Span {
        (self.base_offset + start)..(self.base_offset + end)
    }

    fn err_lex(&mut self, start: usize, end: usize, msg: impl Into<String>, help: &str) {
        let sp = self.span(start, end.max(start));
        let diag = Diagnostic::user_source_with_span(
            "E-PY-LEX",
            "lex",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: sp.start,
                end: sp.end,
            },
            help,
        );
        self.bag.push_boxed(diag);
    }

    fn err_indent(
        &mut self,
        start: usize,
        end: usize,
        msg: impl Into<String>,
        related_span: Option<Span>,
    ) {
        let sp = self.span(start, end.max(start));
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-INDENT",
            "lex",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: sp.start,
                end: sp.end,
            },
            "use consistent spaces (not mixed tabs and spaces) matching an enclosing block indentation",
        );
        if let Some(rel) = related_span {
            if rel.end > rel.start {
                diag.related.push(RelatedSpan::new(
                    self.file.to_owned(),
                    rel.start,
                    rel.end,
                    "enclosing indentation level started here",
                ));
            }
        }
        self.bag.push_boxed(diag);
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }
}

// --- try_lex_string_or_prefix ---
impl<'a> Lexer<'a> {
    fn try_lex_string_or_prefix(&mut self) -> Option<Token> {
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
