use super::*;

pub(super) fn tokenize_bag_with_mode(
    source: &str,
    file: &str,
    mode: CStandardMode,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &source[i..];
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else {
                bag.push_boxed(c11_error(
                    file,
                    i..source.len(),
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated block comment",
                ));
                break;
            };
            i += end + 4;
            continue;
        }
        if b == b'#' {
            bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                file,
                i..i + 1,
                "c11.preprocessor",
                "preprocessor directives are excluded from explicit-manifest c11/0.2",
                "list all source files explicitly in project.json",
            ));
            i += rest.find('\n').unwrap_or(rest.len());
            if *recovery_steps == 0 {
                break;
            }
            *recovery_steps -= 1;
            continue;
        }
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let text = &source[start..i];
            match decode_char_literal(text) {
                Some(val) => tokens.push(Token {
                    kind: TokenKind::CharLit(val),
                    span: start..i,
                }),
                None => {
                    bag.push_boxed(c11_error(
                        file,
                        start..i,
                        "E-C11-SYNTAX",
                        "parse",
                        "invalid character literal",
                    ));
                    if *recovery_steps == 0 {
                        break;
                    }
                    *recovery_steps -= 1;
                }
            }
            continue;
        }
        if rest.starts_with("L\"") {
            match tokenize_wide_literal_fn::scan_wide_string_literal(bytes, i) {
                Ok((token, next)) => {
                    tokens.push(token);
                    i = next;
                }
                Err((span, msg)) => {
                    bag.push_boxed(c11_error(file, span, "E-C11-SYNTAX", "parse", msg));
                    if *recovery_steps == 0 {
                        break;
                    }
                    *recovery_steps -= 1;
                    i = (i + 2).min(bytes.len());
                }
            }
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            let mut decoded = Vec::new();
            let mut bad = false;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    break;
                }
                if bytes[i] == b'\\' {
                    match decode_escape_at(bytes, i) {
                        Ok((val, next)) => {
                            decoded.push(val);
                            i = next;
                        }
                        Err(msg) => {
                            bag.push_boxed(c11_error(file, start..i, "E-C11-SYNTAX", "parse", msg));
                            if *recovery_steps == 0 {
                                break;
                            }
                            *recovery_steps -= 1;
                            bad = true;
                            i += 1;
                        }
                    }
                    continue;
                }
                decoded.push(bytes[i]);
                i += 1;
            }
            if !closed {
                bag.push_boxed(c11_error(
                    file,
                    start..i,
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated string literal",
                ));
                if *recovery_steps == 0 {
                    break;
                }
                *recovery_steps -= 1;
                continue;
            }
            if bad {
                continue;
            }
            tokens.push(Token {
                kind: TokenKind::StringLit(decoded),
                span: start..i,
            });
            continue;
        }
        // C23 u8'x' / u8"..." UTF-8 literal prefix
        if rest.starts_with("u8'") || rest.starts_with("u8\"") {
            i += 2;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &source[start..i];
            // GCC pedantic-warning switch; semantically transparent, so the
            // token stream must not see it (kernel __extension__ typedefs).
            if word == "__extension__" {
                continue;
            }
            let canonical = canonical_keyword(word);
            let kind = if canonical.is_some() || is_keyword_for_mode(word, mode) {
                TokenKind::Keyword(canonical.unwrap_or(word).to_owned())
            } else {
                TokenKind::Ident(word.to_owned())
            };
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            let is_hex = rest.starts_with("0x") || rest.starts_with("0X");
            let is_bin = rest.starts_with("0b") || rest.starts_with("0B");
            if is_hex || is_bin {
                i += 2;
            }
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\'' && bytes.get(i + 1).is_some_and(|n| n.is_ascii_alphanumeric()) {
                    i += 1;
                    continue;
                }
                if c.is_ascii_alphanumeric() || c == b'.' {
                    if matches!(c, b'e' | b'E')
                        && !is_hex
                        && !is_bin
                        && bytes.get(i + 1).is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        i += 2;
                        continue;
                    }
                    if matches!(c, b'p' | b'P')
                        && is_hex
                        && bytes.get(i + 1).is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        i += 2;
                        continue;
                    }
                    i += 1;
                } else {
                    break;
                }
            }
            let text = &source[start..i];
            let kind = if is_float_text(text) {
                TokenKind::FloatLit(text.to_owned())
            } else {
                TokenKind::IntLit(text.to_owned())
            };
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }
        if let Some(op) = [
            "...", "<<=", ">>=", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "++", "--", "+=",
            "-=", "*=", "/=", "%=", "&=", "^=", "|=", "->",
        ]
        .into_iter()
        .find(|op| rest.starts_with(op))
        {
            tokens.push(Token {
                kind: TokenKind::Symbol(op.to_owned()),
                span: i..i + op.len(),
            });
            i += op.len();
            continue;
        }
        if "(){}[];,+-*/%=!<>&|^~?:.".contains(b as char) {
            tokens.push(Token {
                kind: TokenKind::Symbol(rest[..1].to_owned()),
                span: i..i + 1,
            });
            i += 1;
            continue;
        }
        let ch = rest.chars().next().expect("non-empty rest");
        bag.push_boxed(c11_error(
            file,
            i..i + ch.len_utf8(),
            "E-C11-SYNTAX",
            "parse",
            format!("unexpected character {ch:?}"),
        ));
        i += ch.len_utf8();
        if *recovery_steps == 0 {
            break;
        }
        *recovery_steps -= 1;
    }
    tokens
}
