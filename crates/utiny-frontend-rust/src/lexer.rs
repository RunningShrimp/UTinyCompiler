//! Rust 2024 Lexer with exact byte spans and macro-expansion provenance tracking.

use std::sync::Arc;
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- is_ident_start_byte_fn ---
fn is_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_raw_string_start(bytes: &[u8], mut pos: usize) -> bool {
    while pos < bytes.len() && bytes[pos] == b'#' {
        pos += 1;
    }
    pos < bytes.len() && bytes[pos] == b'"'
}

fn lex_raw_string(
    file: &str,
    src: &str,
    mut pos: usize,
    tok_start: usize,
    bag: &mut DiagnosticBag,
) -> Option<(String, usize)> {
    let bytes = src.as_bytes();
    let mut hashes = 0_usize;
    while pos < bytes.len() && bytes[pos] == b'#' {
        hashes += 1;
        pos += 1;
    }
    if pos >= bytes.len() || bytes[pos] != b'"' {
        return None;
    }
    pos += 1;
    let content_start = pos;
    while pos < bytes.len() {
        if bytes[pos] == b'"' {
            let mut h = 0;
            while h < hashes && pos + 1 + h < bytes.len() && bytes[pos + 1 + h] == b'#' {
                h += 1;
            }
            if h == hashes {
                let text = src[content_start..pos].to_owned();
                return Some((text, pos + 1 + hashes));
            }
        }
        pos += 1;
    }
    bag.push_boxed(Diagnostic::user_source_with_span(
        "E-RUST-SYNTAX",
        "parse",
        "unterminated raw string literal",
        SourceSpan {
            file: file.to_owned(),
            start: tok_start,
            end: bytes.len(),
        },
        "terminate raw string with matching `\"` and `#` count",
    ));
    None
}

fn lex_cooked_string(
    file: &str,
    src: &str,
    quote_pos: usize,
    tok_start: usize,
    is_byte: bool,
    bag: &mut DiagnosticBag,
) -> (String, usize) {
    let bytes = src.as_bytes();
    let mut i = quote_pos + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return (out, i + 1);
        }
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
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
                b'\\' => {
                    out.push('\\');
                    i += 1;
                }
                b'"' => {
                    out.push('"');
                    i += 1;
                }
                b'\'' => {
                    out.push('\'');
                    i += 1;
                }
                b'0' => {
                    out.push('\0');
                    i += 1;
                }
                b'\n' | b'\r' => {
                    // Line continuation escape
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                }
                b'x' => {
                    i += 1;
                    if i + 2 <= bytes.len() {
                        if let Ok(v) = u8::from_str_radix(&src[i..i + 2], 16) {
                            if !is_byte && v > 0x7F {
                                bag.push_boxed(Diagnostic::user_source_with_span(
                                    "E-RUST-SYNTAX",
                                    "parse",
                                    "out-of-range ASCII hex escape in string literal",
                                    SourceSpan {
                                        file: file.to_owned(),
                                        start: i.saturating_sub(2),
                                        end: i + 2,
                                    },
                                    "use `\\u{...}` for non-ASCII Unicode code points",
                                ));
                            } else {
                                out.push(v as char);
                            }
                            i += 2;
                            continue;
                        }
                    }
                    bag.push_boxed(Diagnostic::user_source_with_span(
                        "E-RUST-SYNTAX",
                        "parse",
                        "invalid `\\xNN` escape sequence in string literal",
                        SourceSpan {
                            file: file.to_owned(),
                            start: i.saturating_sub(2),
                            end: (i + 2).min(bytes.len()),
                        },
                        "use two hex digits after `\\x`",
                    ));
                }
                b'u' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                    let esc_start = i - 1;
                    i += 2;
                    let hex_start = i;
                    while i < bytes.len() && bytes[i] != b'}' && bytes[i] != b'"' {
                        i += 1;
                    }
                    let hex: String = src[hex_start..i].chars().filter(|&c| c != '_').collect();
                    if i < bytes.len() && bytes[i] == b'}' {
                        i += 1;
                        if let Ok(code) = u32::from_str_radix(&hex, 16) {
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                                continue;
                            }
                        }
                    }
                    bag.push_boxed(Diagnostic::user_source_with_span(
                        "E-RUST-SYNTAX",
                        "parse",
                        "invalid Unicode escape sequence `\\u{...}`",
                        SourceSpan {
                            file: file.to_owned(),
                            start: esc_start,
                            end: i.min(bytes.len()),
                        },
                        "provide a valid Unicode scalar value in hex inside `\\u{...}`",
                    ));
                }
                other => {
                    bag.push_boxed(Diagnostic::user_source_with_span(
                        "E-RUST-SYNTAX",
                        "parse",
                        format!("unknown escape sequence `\\{}`", other as char),
                        SourceSpan {
                            file: file.to_owned(),
                            start: i - 1,
                            end: i + 1,
                        },
                        "use a valid Rust string escape such as `\\n`, `\\t`, `\\\\`, or `\\\"`",
                    ));
                    i += 1;
                }
            }
        } else {
            let ch = src[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8().max(1);
        }
    }
    bag.push_boxed(Diagnostic::user_source_with_span(
        "E-RUST-SYNTAX",
        "parse",
        "unterminated string literal",
        SourceSpan {
            file: file.to_owned(),
            start: tok_start,
            end: bytes.len(),
        },
        "add a closing `\"` to terminate the string literal",
    ));
    (out, bytes.len())
}

fn is_char_literal_start(src: &str, quote_pos: usize) -> bool {
    let rest = &src[quote_pos + 1..];
    let mut chars = rest.chars();
    match chars.next() {
        None => false,
        Some('\\') => true,
        Some('\'') => false,
        Some('\n') | Some('\r') => false,
        Some(_) => matches!(chars.next(), Some('\'')),
    }
}

// --- lex_char_literal_fn ---
fn lex_char_literal(
    file: &str,
    src: &str,
    quote_pos: usize,
    tok_start: usize,
    is_byte: bool,
    bag: &mut DiagnosticBag,
) -> (char, usize) {
    let bytes = src.as_bytes();
    let mut i = quote_pos + 1;
    let ch = if i < bytes.len() && bytes[i] == b'\\' {
        i += 1;
        if i >= bytes.len() {
            '\0'
        } else {
            match bytes[i] {
                b'n' => {
                    i += 1;
                    '\n'
                }
                b'r' => {
                    i += 1;
                    '\r'
                }
                b't' => {
                    i += 1;
                    '\t'
                }
                b'\\' => {
                    i += 1;
                    '\\'
                }
                b'\'' => {
                    i += 1;
                    '\''
                }
                b'"' => {
                    i += 1;
                    '"'
                }
                b'0' => {
                    i += 1;
                    '\0'
                }
                b'x' => {
                    i += 1;
                    let hex_end = (i + 2).min(bytes.len());
                    let val = u8::from_str_radix(&src[i..hex_end], 16).unwrap_or(0);
                    i = hex_end;
                    val as char
                }
                b'u' if !is_byte && i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                    i += 2;
                    let hs = i;
                    while i < bytes.len() && bytes[i] != b'}' && bytes[i] != b'\'' {
                        i += 1;
                    }
                    let hex: String = src[hs..i].chars().filter(|&c| c != '_').collect();
                    if i < bytes.len() && bytes[i] == b'}' {
                        i += 1;
                    }
                    u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .unwrap_or('\0')
                }
                other => {
                    i += 1;
                    other as char
                }
            }
        }
    } else if i < bytes.len() {
        let c = src[i..].chars().next().unwrap_or('\0');
        i += c.len_utf8().max(1);
        c
    } else {
        '\0'
    };

    if i < bytes.len() && bytes[i] == b'\'' {
        i += 1;
    } else {
        bag.push_boxed(Diagnostic::user_source_with_span(
            "E-RUST-SYNTAX",
            "parse",
            "unterminated character literal",
            SourceSpan {
                file: file.to_owned(),
                start: tok_start,
                end: i.min(bytes.len()),
            },
            "terminate the character literal with a closing `'`",
        ));
    }
    (ch, i)
}

fn lex_number(file: &str, src: &str, start: usize, bag: &mut DiagnosticBag) -> (TokenKind, usize) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = start;

    // Radix prefix: 0x, 0o, 0b
    if bytes[i] == b'0' && i + 1 < len {
        let radix = match bytes[i + 1] {
            b'x' | b'X' => Some(16),
            b'o' | b'O' => Some(8),
            b'b' | b'B' => Some(2),
            _ => None,
        };
        if let Some(radix) = radix {
            i += 2;
            let digits_start = i;
            while i < len {
                let b = bytes[i];
                let ok = match radix {
                    16 => b.is_ascii_hexdigit() || b == b'_',
                    8 => (b'0'..=b'7').contains(&b) || b == b'_',
                    2 => b == b'0' || b == b'1' || b == b'_',
                    _ => false,
                };
                if ok {
                    i += 1;
                } else {
                    break;
                }
            }
            let cleaned: String = src[digits_start..i].chars().filter(|&c| c != '_').collect();
            let suffix = consume_num_suffix(src, &mut i);
            let value = u128::from_str_radix(&cleaned, radix).unwrap_or_else(|_| {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-RUST-SYNTAX",
                    "parse",
                    format!("invalid integer literal `{}`", &src[start..i]),
                    SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: i,
                    },
                    "check radix digits and integer range",
                ));
                0
            });
            return (
                TokenKind::IntLit {
                    raw: src[start..i].to_owned(),
                    value,
                    suffix,
                },
                i,
            );
        }
    }

    // Decimal integer or float
    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    let mut is_float = false;
    // Fractional part: `.` followed by digit (NOT `..` and NOT `.ident`)
    if i < len && bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit() {
        is_float = true;
        i += 1;
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    // Exponent part `e`/`E`
    if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
        is_float = true;
        i += 1;
        if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }

    let num_end = i;
    let suffix = consume_num_suffix(src, &mut i);
    if matches!(suffix.as_deref(), Some("f32" | "f64")) {
        is_float = true;
    }

    let cleaned: String = src[start..num_end].chars().filter(|&c| c != '_').collect();
    if is_float {
        let val: f64 = cleaned.parse().unwrap_or_else(|_| {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-SYNTAX",
                "parse",
                format!("invalid floating-point literal `{}`", &src[start..i]),
                SourceSpan {
                    file: file.to_owned(),
                    start,
                    end: i,
                },
                "provide a valid decimal or scientific-notation floating-point literal",
            ));
            0.0
        });
        (
            TokenKind::FloatLit {
                raw: src[start..i].to_owned(),
                value_bits: val.to_bits(),
                suffix,
            },
            i,
        )
    } else {
        let value = cleaned.parse::<u128>().unwrap_or_else(|_| {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-SYNTAX",
                "parse",
                format!("invalid integer literal `{}`", &src[start..i]),
                SourceSpan {
                    file: file.to_owned(),
                    start,
                    end: i,
                },
                "keep integer literals within range",
            ));
            0
        });
        (
            TokenKind::IntLit {
                raw: src[start..i].to_owned(),
                value,
                suffix,
            },
            i,
        )
    }
}

fn consume_num_suffix(src: &str, pos: &mut usize) -> Option<String> {
    let bytes = src.as_bytes();
    if *pos < bytes.len() && is_ident_start_byte(bytes[*pos]) {
        let s = *pos;
        while *pos < bytes.len() && is_ident_continue_byte(bytes[*pos]) {
            *pos += 1;
        }
        Some(src[s..*pos].to_owned())
    } else {
        None
    }
}

// --- lex_file_fn ---
pub fn lex_file(file: &str, src: &str, bag: &mut DiagnosticBag) -> Vec<Token> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0_usize;
    let mut tokens = Vec::new();

    // Skip optional UTF-8 BOM
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        i = 3;
    }

    while i < len {
        i = skip_trivia(file, bytes, i, bag);
        if i >= len {
            break;
        }
        let b = bytes[i];
        let start = i;

        // Raw byte string `br"..."` / `br#"..."#`
        if b == b'b' && i + 1 < len && bytes[i + 1] == b'r' && is_raw_string_start(bytes, i + 2) {
            if let Some((raw_str, end)) = lex_raw_string(file, src, i + 2, start, bag) {
                tokens.push(Token {
                    kind: TokenKind::ByteStrLit(raw_str.into_bytes()),
                    span: SourceSpan {
                        file: file.to_owned(),
                        start,
                        end,
                    },
                    origin: None,
                });
                i = end;
                continue;
            }
            break;
        }

        // Byte string `b"..."`
        if b == b'b' && i + 1 < len && bytes[i + 1] == b'"' {
            let (s, end) = lex_cooked_string(file, src, i + 1, start, true, bag);
            tokens.push(Token {
                kind: TokenKind::ByteStrLit(s.into_bytes()),
                span: SourceSpan {
                    file: file.to_owned(),
                    start,
                    end,
                },
                origin: None,
            });
            i = end;
            continue;
        }

        // Byte literal `b'...'`
        if b == b'b' && i + 1 < len && bytes[i + 1] == b'\'' {
            let (ch, end) = lex_char_literal(file, src, i + 1, start, true, bag);
            tokens.push(Token {
                kind: TokenKind::ByteLit((ch as u32 & 0xFF) as u8),
                span: SourceSpan {
                    file: file.to_owned(),
                    start,
                    end,
                },
                origin: None,
            });
            i = end;
            continue;
        }

        // Raw string `r"..."` / `r#"..."#`
        if b == b'r' && is_raw_string_start(bytes, i + 1) {
            if let Some((raw_str, end)) = lex_raw_string(file, src, i + 1, start, bag) {
                tokens.push(Token {
                    kind: TokenKind::StrLit(raw_str),
                    span: SourceSpan {
                        file: file.to_owned(),
                        start,
                        end,
                    },
                    origin: None,
                });
                i = end;
                continue;
            }
            break;
        }

        // Raw identifier `r#ident`
        if b == b'r' && i + 2 < len && bytes[i + 1] == b'#' && is_ident_start_byte(bytes[i + 2]) {
            i += 2;
            let id_start = i;
            while i < len && is_ident_continue_byte(bytes[i]) {
                i += 1;
            }
            let ident = src[id_start..i].to_owned();
            tokens.push(Token {
                kind: TokenKind::Ident(ident),
                span: SourceSpan {
                    file: file.to_owned(),
                    start,
                    end: i,
                },
                origin: None,
            });
            continue;
        }

        // String literal `"..."`
        if b == b'"' {
            let (s, end) = lex_cooked_string(file, src, i, start, false, bag);
            tokens.push(Token {
                kind: TokenKind::StrLit(s),
                span: SourceSpan {
                    file: file.to_owned(),
                    start,
                    end,
                },
                origin: None,
            });
            i = end;
            continue;
        }

        // Char literal vs Lifetime
        if b == b'\'' {
            if is_char_literal_start(src, i) {
                let (ch, end) = lex_char_literal(file, src, i, start, false, bag);
                tokens.push(Token {
                    kind: TokenKind::CharLit(ch),
                    span: SourceSpan {
                        file: file.to_owned(),
                        start,
                        end,
                    },
                    origin: None,
                });
                i = end;
                continue;
            }
            // Lifetime `'a`, `'static`, `'_`
            i += 1;
            let lt_start = i;
            if i < len && is_ident_start_byte(bytes[i]) {
                while i < len && is_ident_continue_byte(bytes[i]) {
                    i += 1;
                }
                let name = src[lt_start..i].to_owned();
                tokens.push(Token {
                    kind: TokenKind::Lifetime(name),
                    span: SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: i,
                    },
                    origin: None,
                });
            } else {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-RUST-SYNTAX",
                    "parse",
                    "unterminated character literal or malformed lifetime",
                    SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: i.min(len),
                    },
                    "provide a valid character literal like `'a'` or lifetime like `'a`",
                ));
            }
            continue;
        }

        // Identifier or keyword (ASCII + Unicode XID fallback for non-ASCII letters)
        if is_ident_start_byte(b) || b >= 0x80 {
            let ch = src[i..].chars().next().unwrap();
            if ch.is_alphabetic() || ch == '_' {
                i += ch.len_utf8();
                while i < len {
                    let next = src[i..].chars().next().unwrap();
                    if next.is_alphanumeric() || next == '_' {
                        i += next.len_utf8();
                    } else {
                        break;
                    }
                }
                let ident = src[start..i].to_owned();
                tokens.push(Token {
                    kind: TokenKind::Ident(ident),
                    span: SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: i,
                    },
                    origin: None,
                });
                continue;
            }
        }

        // Numeric literal (int or float)
        if b.is_ascii_digit() {
            let (kind, end) = lex_number(file, src, i, bag);
            tokens.push(Token {
                kind,
                span: SourceSpan {
                    file: file.to_owned(),
                    start,
                    end,
                },
                origin: None,
            });
            i = end;
            continue;
        }

        // Multi-char and single-char punctuation
        let Some((kind, width)) = lex_punctuation(bytes, i, b) else {
            let ch = src[i..].chars().next().unwrap_or('\u{FFFD}');
            let w = ch.len_utf8().max(1);
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-SYNTAX",
                "parse",
                format!("unexpected character `{ch}` in Rust source"),
                SourceSpan {
                    file: file.to_owned(),
                    start,
                    end: (start + w).min(len),
                },
                "remove or escape the unexpected character",
            ));
            i += w;
            continue;
        };
        i += width;
        tokens.push(Token {
            kind,
            span: SourceSpan {
                file: file.to_owned(),
                start,
                end: i,
            },
            origin: None,
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: file.to_owned(),
            start: len,
            end: len,
        },
        origin: None,
    });
    tokens
}

// --- punctuation ---
/// Classify the punctuation token starting at byte offset `i`.
///
/// Returns the token kind and its byte width, or `None` when the byte does
/// not start a known punctuation token.
fn lex_punctuation(bytes: &[u8], i: usize, b: u8) -> Option<(TokenKind, usize)> {
    let rest = &bytes[i..];
    if rest.starts_with(b"..=") {
        Some((TokenKind::DotDotEq, 3))
    } else if rest.starts_with(b"...") {
        Some((TokenKind::DotDotDot, 3))
    } else if rest.starts_with(b"<<=") {
        Some((TokenKind::ShlEq, 3))
    } else if rest.starts_with(b">>=") {
        Some((TokenKind::ShrEq, 3))
    } else if rest.starts_with(b"::") {
        Some((TokenKind::ColonColon, 2))
    } else if rest.starts_with(b"->") {
        Some((TokenKind::Arrow, 2))
    } else if rest.starts_with(b"=>") {
        Some((TokenKind::FatArrow, 2))
    } else if rest.starts_with(b"..") {
        Some((TokenKind::DotDot, 2))
    } else if rest.starts_with(b"==") {
        Some((TokenKind::EqEq, 2))
    } else if rest.starts_with(b"!=") {
        Some((TokenKind::NotEq, 2))
    } else if rest.starts_with(b"<=") {
        Some((TokenKind::Le, 2))
    } else if rest.starts_with(b">=") {
        Some((TokenKind::Ge, 2))
    } else if rest.starts_with(b"&&") {
        Some((TokenKind::AndAnd, 2))
    } else if rest.starts_with(b"||") {
        Some((TokenKind::OrOr, 2))
    } else if rest.starts_with(b"<<") {
        Some((TokenKind::Shl, 2))
    } else if rest.starts_with(b">>") {
        Some((TokenKind::Shr, 2))
    } else if rest.starts_with(b"+=") {
        Some((TokenKind::PlusEq, 2))
    } else if rest.starts_with(b"-=") {
        Some((TokenKind::MinusEq, 2))
    } else if rest.starts_with(b"*=") {
        Some((TokenKind::StarEq, 2))
    } else if rest.starts_with(b"/=") {
        Some((TokenKind::SlashEq, 2))
    } else if rest.starts_with(b"%=") {
        Some((TokenKind::PercentEq, 2))
    } else if rest.starts_with(b"&=") {
        Some((TokenKind::AmpEq, 2))
    } else if rest.starts_with(b"|=") {
        Some((TokenKind::PipeEq, 2))
    } else if rest.starts_with(b"^=") {
        Some((TokenKind::CaretEq, 2))
    } else {
        match b {
            b'(' => Some((TokenKind::LParen, 1)),
            b')' => Some((TokenKind::RParen, 1)),
            b'[' => Some((TokenKind::LBracket, 1)),
            b']' => Some((TokenKind::RBracket, 1)),
            b'{' => Some((TokenKind::LBrace, 1)),
            b'}' => Some((TokenKind::RBrace, 1)),
            b'+' => Some((TokenKind::Plus, 1)),
            b'-' => Some((TokenKind::Minus, 1)),
            b'*' => Some((TokenKind::Star, 1)),
            b'/' => Some((TokenKind::Slash, 1)),
            b'%' => Some((TokenKind::Percent, 1)),
            b'!' => Some((TokenKind::Bang, 1)),
            b'&' => Some((TokenKind::Amp, 1)),
            b'|' => Some((TokenKind::Pipe, 1)),
            b'^' => Some((TokenKind::Caret, 1)),
            b'=' => Some((TokenKind::Eq, 1)),
            b'<' => Some((TokenKind::Lt, 1)),
            b'>' => Some((TokenKind::Gt, 1)),
            b'.' => Some((TokenKind::Dot, 1)),
            b',' => Some((TokenKind::Comma, 1)),
            b';' => Some((TokenKind::Semi, 1)),
            b':' => Some((TokenKind::Colon, 1)),
            b'@' => Some((TokenKind::At, 1)),
            b'#' => Some((TokenKind::Pound, 1)),
            b'$' => Some((TokenKind::Dollar, 1)),
            b'?' => Some((TokenKind::Question, 1)),
            b'~' => Some((TokenKind::Tilde, 1)),
            _ => None,
        }
    }
}

// --- skip_trivia ---
/// Skip whitespace and comments starting at byte offset `i`.
///
/// Returns the offset of the first byte that is neither whitespace nor part of
/// a line or block comment.
fn skip_trivia(file: &str, bytes: &[u8], mut i: usize, bag: &mut DiagnosticBag) -> usize {
    let len = bytes.len();
    loop {
        if i >= len {
            return i;
        }
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `//...`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1_usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-RUST-SYNTAX",
                    "parse",
                    "unterminated block comment",
                    SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: len,
                    },
                    "close every `/*` comment with a matching `*/`",
                ));
            }
            continue;
        }
        return i;
    }
}

// --- macro_origin ---
/// Provenance recorded when a token is produced by expanding a `macro_rules!` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroOrigin {
    pub macro_name: String,
    pub call_span: SourceSpan,
    pub def_span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    // Identifiers & keywords
    Ident(String),
    Lifetime(String), // e.g. `'a` stores `"a"` (without leading `'`)
    // Literals
    IntLit {
        raw: String,
        value: u128,
        suffix: Option<String>,
    },
    FloatLit {
        raw: String,
        value_bits: u64,
        suffix: Option<String>,
    },
    CharLit(char),
    ByteLit(u8),
    StrLit(String),
    ByteStrLit(Vec<u8>),
    // Delimiters
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    // Punctuation & operators
    ColonColon, // ::
    Arrow,      // ->
    FatArrow,   // =>
    DotDotEq,   // ..=
    DotDotDot,  // ...
    DotDot,     // ..
    EqEq,       // ==
    NotEq,      // !=
    Le,         // <=
    Ge,         // >=
    AndAnd,     // &&
    OrOr,       // ||
    ShlEq,      // <<=
    ShrEq,      // >>=
    Shl,        // <<
    Shr,        // >>
    PlusEq,     // +=
    MinusEq,    // -=
    StarEq,     // *=
    SlashEq,    // /=
    PercentEq,  // %=
    AmpEq,      // &=
    PipeEq,     // |=
    CaretEq,    // ^=
    Plus,       // +
    Minus,      // -
    Star,       // *
    Slash,      // /
    Percent,    // %
    Bang,       // !
    Amp,        // &
    Pipe,       // |
    Caret,      // ^
    Eq,         // =
    Lt,         // <
    Gt,         // >
    Dot,        // .
    Comma,      // ,
    Semi,       // ;
    Colon,      // :
    At,         // @
    Pound,      // #
    Dollar,     // $
    Question,   // ?
    Tilde,      // ~
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: SourceSpan,
    pub origin: Option<Arc<MacroOrigin>>,
}

impl Token {
    pub fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.kind, TokenKind::Ident(s) if s == kw)
    }

    pub fn display_text(&self) -> String {
        match &self.kind {
            TokenKind::Ident(s) => s.clone(),
            TokenKind::Lifetime(s) => format!("'{s}"),
            TokenKind::IntLit { raw, .. } | TokenKind::FloatLit { raw, .. } => raw.clone(),
            TokenKind::CharLit(c) => format!("{c:?}"),
            TokenKind::ByteLit(b) => format!("b'{}'", *b as char),
            TokenKind::StrLit(s) => format!("{s:?}"),
            TokenKind::ByteStrLit(b) => format!("b{:?}", String::from_utf8_lossy(b)),
            TokenKind::LParen => "(".to_owned(),
            TokenKind::RParen => ")".to_owned(),
            TokenKind::LBracket => "[".to_owned(),
            TokenKind::RBracket => "]".to_owned(),
            TokenKind::LBrace => "{".to_owned(),
            TokenKind::RBrace => "}".to_owned(),
            TokenKind::ColonColon => "::".to_owned(),
            TokenKind::Arrow => "->".to_owned(),
            TokenKind::FatArrow => "=>".to_owned(),
            TokenKind::DotDotEq => "..=".to_owned(),
            TokenKind::DotDotDot => "...".to_owned(),
            TokenKind::DotDot => "..".to_owned(),
            TokenKind::EqEq => "==".to_owned(),
            TokenKind::NotEq => "!=".to_owned(),
            TokenKind::Le => "<=".to_owned(),
            TokenKind::Ge => ">=".to_owned(),
            TokenKind::AndAnd => "&&".to_owned(),
            TokenKind::OrOr => "||".to_owned(),
            TokenKind::ShlEq => "<<=".to_owned(),
            TokenKind::ShrEq => ">>=".to_owned(),
            TokenKind::Shl => "<<".to_owned(),
            TokenKind::Shr => ">>".to_owned(),
            TokenKind::PlusEq => "+=".to_owned(),
            TokenKind::MinusEq => "-=".to_owned(),
            TokenKind::StarEq => "*=".to_owned(),
            TokenKind::SlashEq => "/=".to_owned(),
            TokenKind::PercentEq => "%=".to_owned(),
            TokenKind::AmpEq => "&=".to_owned(),
            TokenKind::PipeEq => "|=".to_owned(),
            TokenKind::CaretEq => "^=".to_owned(),
            TokenKind::Plus => "+".to_owned(),
            TokenKind::Minus => "-".to_owned(),
            TokenKind::Star => "*".to_owned(),
            TokenKind::Slash => "/".to_owned(),
            TokenKind::Percent => "%".to_owned(),
            TokenKind::Bang => "!".to_owned(),
            TokenKind::Amp => "&".to_owned(),
            TokenKind::Pipe => "|".to_owned(),
            TokenKind::Caret => "^".to_owned(),
            TokenKind::Eq => "=".to_owned(),
            TokenKind::Lt => "<".to_owned(),
            TokenKind::Gt => ">".to_owned(),
            TokenKind::Dot => ".".to_owned(),
            TokenKind::Comma => ",".to_owned(),
            TokenKind::Semi => ";".to_owned(),
            TokenKind::Colon => ":".to_owned(),
            TokenKind::At => "@".to_owned(),
            TokenKind::Pound => "#".to_owned(),
            TokenKind::Dollar => "$".to_owned(),
            TokenKind::Question => "?".to_owned(),
            TokenKind::Tilde => "~".to_owned(),
            TokenKind::Eof => "<eof>".to_owned(),
        }
    }
}

pub fn is_rust_keyword(s: &str) -> bool {
    matches!(
        s,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "gen"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "union"
            | "unsafe"
            | "use"
            | "where"
            | "while"
    )
}
