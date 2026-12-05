use super::*;

pub fn tokenize(
    file: &str,
    src: &str,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0_usize;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment (preserved fallthrough marker from preproc or direct)
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if src[start..i].to_ascii_lowercase().contains("fallthrough") {
                tokens.push(Token {
                    kind: TokenKind::FallthroughComment,
                    span: start..i,
                });
            }
            continue;
        }
        // Block comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                i = len;
                bag.push(syntax_err(file, start..i, "unterminated block comment"));
            } else if src[start..i].to_ascii_lowercase().contains("fallthrough") {
                tokens.push(Token {
                    kind: TokenKind::FallthroughComment,
                    span: start..i,
                });
            }
            continue;
        }

        // Raw string literal: R"delim(...)delim" or u8R"..."
        if let Some((raw_bytes, next_i)) = try_lex_raw_string(src, i) {
            tokens.push(Token {
                kind: TokenKind::StrLit(raw_bytes),
                span: i..next_i,
            });
            i = next_i;
            continue;
        }

        // Prefixed string/char literals: u8"...", u"...", U"...", L"...", u8'...', etc.
        if let Some(prefix_len) = string_or_char_prefix_len(bytes, i) {
            let q = bytes[i + prefix_len];
            let start = i;
            i += prefix_len;
            if q == b'"' {
                let (sbytes, next_i, ok) = lex_string_lit(bytes, i);
                if !ok {
                    bag.push(syntax_err(
                        file,
                        start..next_i,
                        "unterminated string literal",
                    ));
                }
                tokens.push(Token {
                    kind: TokenKind::StrLit(sbytes),
                    span: start..next_i,
                });
                i = next_i;
                continue;
            } else {
                let (ch, next_i, ok) = lex_char_lit(bytes, i);
                if !ok {
                    bag.push(syntax_err(file, start..next_i, "invalid character literal"));
                }
                tokens.push(Token {
                    kind: TokenKind::CharLit(ch),
                    span: start..next_i,
                });
                i = next_i;
                continue;
            }
        }

        // Plain string literal
        if b == b'"' {
            let start = i;
            let (sbytes, next_i, ok) = lex_string_lit(bytes, i);
            if !ok {
                bag.push(syntax_err(
                    file,
                    start..next_i,
                    "unterminated string literal",
                ));
            }
            tokens.push(Token {
                kind: TokenKind::StrLit(sbytes),
                span: start..next_i,
            });
            i = next_i;
            continue;
        }

        // Plain char literal
        if b == b'\'' {
            let start = i;
            let (ch, next_i, ok) = lex_char_lit(bytes, i);
            if !ok {
                bag.push(syntax_err(file, start..next_i, "invalid character literal"));
            }
            tokens.push(Token {
                kind: TokenKind::CharLit(ch),
                span: start..next_i,
            });
            i = next_i;
            continue;
        }

        // Identifiers & keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &src[start..i];
            let kind = match match_keyword(word) {
                Some("and") => TokenKind::Sym("&&"),
                Some("or") => TokenKind::Sym("||"),
                Some("not") => TokenKind::Sym("!"),
                Some(kw) => TokenKind::Kw(kw),
                None => TokenKind::Ident(word.to_owned()),
            };
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }

        // Numeric literals (including leading '.' float like .5)
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            let (kind, next_i, err_msg) = lex_number(src, i);
            if let Some(msg) = err_msg {
                bag.push(syntax_err(file, start..next_i, msg));
            }
            tokens.push(Token {
                kind,
                span: start..next_i,
            });
            i = next_i;
            continue;
        }

        // Multi-character operators (longest match first)
        let rest = &src[i..];
        let matched_sym: Option<&'static str> = [
            "<=>", "<<=", ">>=", "->*", "...", "::", "->", ".*", "<<", ">>", "<=", ">=", "==",
            "!=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "[[",
            "]]",
        ]
        .into_iter()
        .find(|op| {
            // Do not greedily combine `]]` unless balanced attribute context? Wait:
            // `a[b[0]]` has `]]`! NEVER lex `]]` as a single token — lex `]` individually!
            *op != "]]" && *op != "[[" && rest.starts_with(op)
        });
        if let Some(op) = matched_sym {
            let start = i;
            i += op.len();
            tokens.push(Token {
                kind: TokenKind::Sym(op),
                span: start..i,
            });
            continue;
        }

        let single_sym: Option<&'static str> = match b {
            b'(' => Some("("),
            b')' => Some(")"),
            b'{' => Some("{"),
            b'}' => Some("}"),
            b'[' => Some("["),
            b']' => Some("]"),
            b';' => Some(";"),
            b',' => Some(","),
            b'.' => Some("."),
            b':' => Some(":"),
            b'?' => Some("?"),
            b'+' => Some("+"),
            b'-' => Some("-"),
            b'*' => Some("*"),
            b'/' => Some("/"),
            b'%' => Some("%"),
            b'&' => Some("&"),
            b'|' => Some("|"),
            b'^' => Some("^"),
            b'~' => Some("~"),
            b'!' => Some("!"),
            b'=' => Some("="),
            b'<' => Some("<"),
            b'>' => Some(">"),
            _ => None,
        };
        if let Some(sym) = single_sym {
            let start = i;
            i += 1;
            tokens.push(Token {
                kind: TokenKind::Sym(sym),
                span: start..i,
            });
            continue;
        }

        // Unknown character — emit syntax error and recover cleanly
        let start = i;
        let ch_len = src[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        bag.push(syntax_err(
            file,
            start..i,
            format!("unexpected character `{}` in C++ source", &src[start..i]),
        ));
        if *recovery_steps == 0 {
            break;
        }
        *recovery_steps -= 1;
    }

    tokens
}

pub(super) fn string_or_char_prefix_len(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes
        .get(i..i + 3)
        .is_some_and(|s| s[0] == b'u' && s[1] == b'8' && (s[2] == b'"' || s[2] == b'\''))
    {
        return Some(2);
    }
    if bytes
        .get(i..i + 2)
        .is_some_and(|s| matches!(s[0], b'u' | b'U' | b'L') && (s[1] == b'"' || s[1] == b'\''))
    {
        return Some(1);
    }
    None
}
