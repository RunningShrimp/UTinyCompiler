use super::*;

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
        let rest = &bytes[i..];
        let (kind, width) = if rest.starts_with(b"..=") {
            (TokenKind::DotDotEq, 3)
        } else if rest.starts_with(b"...") {
            (TokenKind::DotDotDot, 3)
        } else if rest.starts_with(b"<<=") {
            (TokenKind::ShlEq, 3)
        } else if rest.starts_with(b">>=") {
            (TokenKind::ShrEq, 3)
        } else if rest.starts_with(b"::") {
            (TokenKind::ColonColon, 2)
        } else if rest.starts_with(b"->") {
            (TokenKind::Arrow, 2)
        } else if rest.starts_with(b"=>") {
            (TokenKind::FatArrow, 2)
        } else if rest.starts_with(b"..") {
            (TokenKind::DotDot, 2)
        } else if rest.starts_with(b"==") {
            (TokenKind::EqEq, 2)
        } else if rest.starts_with(b"!=") {
            (TokenKind::NotEq, 2)
        } else if rest.starts_with(b"<=") {
            (TokenKind::Le, 2)
        } else if rest.starts_with(b">=") {
            (TokenKind::Ge, 2)
        } else if rest.starts_with(b"&&") {
            (TokenKind::AndAnd, 2)
        } else if rest.starts_with(b"||") {
            (TokenKind::OrOr, 2)
        } else if rest.starts_with(b"<<") {
            (TokenKind::Shl, 2)
        } else if rest.starts_with(b">>") {
            (TokenKind::Shr, 2)
        } else if rest.starts_with(b"+=") {
            (TokenKind::PlusEq, 2)
        } else if rest.starts_with(b"-=") {
            (TokenKind::MinusEq, 2)
        } else if rest.starts_with(b"*=") {
            (TokenKind::StarEq, 2)
        } else if rest.starts_with(b"/=") {
            (TokenKind::SlashEq, 2)
        } else if rest.starts_with(b"%=") {
            (TokenKind::PercentEq, 2)
        } else if rest.starts_with(b"&=") {
            (TokenKind::AmpEq, 2)
        } else if rest.starts_with(b"|=") {
            (TokenKind::PipeEq, 2)
        } else if rest.starts_with(b"^=") {
            (TokenKind::CaretEq, 2)
        } else {
            match b {
                b'(' => (TokenKind::LParen, 1),
                b')' => (TokenKind::RParen, 1),
                b'[' => (TokenKind::LBracket, 1),
                b']' => (TokenKind::RBracket, 1),
                b'{' => (TokenKind::LBrace, 1),
                b'}' => (TokenKind::RBrace, 1),
                b'+' => (TokenKind::Plus, 1),
                b'-' => (TokenKind::Minus, 1),
                b'*' => (TokenKind::Star, 1),
                b'/' => (TokenKind::Slash, 1),
                b'%' => (TokenKind::Percent, 1),
                b'!' => (TokenKind::Bang, 1),
                b'&' => (TokenKind::Amp, 1),
                b'|' => (TokenKind::Pipe, 1),
                b'^' => (TokenKind::Caret, 1),
                b'=' => (TokenKind::Eq, 1),
                b'<' => (TokenKind::Lt, 1),
                b'>' => (TokenKind::Gt, 1),
                b'.' => (TokenKind::Dot, 1),
                b',' => (TokenKind::Comma, 1),
                b';' => (TokenKind::Semi, 1),
                b':' => (TokenKind::Colon, 1),
                b'@' => (TokenKind::At, 1),
                b'#' => (TokenKind::Pound, 1),
                b'$' => (TokenKind::Dollar, 1),
                b'?' => (TokenKind::Question, 1),
                b'~' => (TokenKind::Tilde, 1),
                _ => {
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
                }
            }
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
