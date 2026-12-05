use super::*;

pub(super) fn restore_tokens(source: &str, spans: TokenSpans) -> Vec<Token<'_>> {
    spans
        .into_iter()
        .map(|(start, end)| {
            let span = start..end;
            let text = if span.is_empty() {
                ";"
            } else {
                &source[span.clone()]
            };
            Token {
                text,
                span,
                ends_line: false,
            }
        })
        .collect()
}

pub(crate) fn tokenize_bag<'a>(
    source: &'a str,
    file: &str,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token<'a>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        let rest = &source[start..];
        let b = bytes[start];
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            if b == b'\n' {
                insert_semicolon(&mut tokens, start);
            }
            index += 1;
            continue;
        }
        if rest.starts_with("//") {
            index += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else {
                bag.push_boxed(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated block comment",
                ));
                break;
            };
            if let Some(off) = comment[..end].find('\n') {
                insert_semicolon(&mut tokens, start + 2 + off);
            }
            index += end + 4;
            continue;
        }

        let ends_line = if b == b'\'' {
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'\'' {
                    index += 1;
                    break;
                }
                index += 1;
            }
            true
        } else if b == b'"' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'"' {
                    index += 1;
                    closed = true;
                    break;
                }
                if bytes[index] == b'\n' {
                    break;
                }
                index += 1;
            }
            if !closed {
                bag.push_boxed(go1_error(
                    file,
                    start..index,
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated string literal",
                ));
                if *recovery_steps == 0 {
                    break;
                }
                *recovery_steps -= 1;
                continue;
            }
            true
        } else if b == b'`' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'`' {
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                bag.push_boxed(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated raw string literal",
                ));
                break;
            }
            true
        } else if starts_identifier(b) {
            index += 1;
            while bytes
                .get(index)
                .is_some_and(|n| n.is_ascii_alphanumeric() || *n == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            !is_keyword(word) || matches!(word, "break" | "continue" | "fallthrough" | "return")
        } else if b.is_ascii_digit()
            || (b == b'.' && bytes.get(start + 1).is_some_and(u8::is_ascii_digit))
        {
            let is_hex = rest.starts_with("0x") || rest.starts_with("0X");
            if is_hex
                || rest.starts_with("0b")
                || rest.starts_with("0B")
                || rest.starts_with("0o")
                || rest.starts_with("0O")
            {
                index += 2;
            }
            while index < bytes.len() {
                let c = bytes[index];
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' {
                    if matches!(c, b'e' | b'E')
                        && !is_hex
                        && bytes
                            .get(index + 1)
                            .is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        index += 2;
                        continue;
                    }
                    if matches!(c, b'p' | b'P')
                        && is_hex
                        && bytes
                            .get(index + 1)
                            .is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        index += 2;
                        continue;
                    }
                    index += 1;
                } else {
                    break;
                }
            }
            true
        } else if let Some(op) = [
            "&^=", "<<=", ">>=", "...", ":=", "&^", "<-", "<=", ">=", "==", "!=", "&&", "||", "<<",
            ">>", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
        ]
        .into_iter()
        .find(|op| rest.starts_with(op))
        {
            index += op.len();
            matches!(op, "++" | "--")
        } else if b"(){}[];=+-*/%!<>.,:&|^~".contains(&b) {
            index += 1;
            matches!(b, b')' | b']' | b'}')
        } else {
            let ch = rest.chars().next().expect("non-empty");
            bag.push_boxed(go1_error(
                file,
                start..start + ch.len_utf8(),
                "E-GO1-SYNTAX",
                "parse",
                format!("unexpected character {ch:?}"),
            ));
            index += ch.len_utf8();
            if *recovery_steps == 0 {
                break;
            }
            *recovery_steps -= 1;
            continue;
        };

        tokens.push(Token {
            text: &source[start..index],
            span: start..index,
            ends_line,
        });
    }
    insert_semicolon(&mut tokens, source.len());
    tokens
}
