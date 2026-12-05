use super::*;

pub(super) fn lex_char_literal(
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

pub(super) fn lex_number(
    file: &str,
    src: &str,
    start: usize,
    bag: &mut DiagnosticBag,
) -> (TokenKind, usize) {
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

pub(super) fn consume_num_suffix(src: &str, pos: &mut usize) -> Option<String> {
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
