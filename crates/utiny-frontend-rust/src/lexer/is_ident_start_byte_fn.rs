use super::*;

pub(super) fn is_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

pub(super) fn is_ident_continue_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub(super) fn is_raw_string_start(bytes: &[u8], mut pos: usize) -> bool {
    while pos < bytes.len() && bytes[pos] == b'#' {
        pos += 1;
    }
    pos < bytes.len() && bytes[pos] == b'"'
}

pub(super) fn lex_raw_string(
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

pub(super) fn lex_cooked_string(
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

pub(super) fn is_char_literal_start(src: &str, quote_pos: usize) -> bool {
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
