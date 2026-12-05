//! Deterministic lexer and lightweight import scanner for `minilang/0.1`.

use std::ops::Range;

use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords
    Module,
    Import,
    Pub,
    Struct,
    Fn,
    Let,
    If,
    Else,
    While,
    Return,
    True,
    False,
    // Literals & identifiers
    Ident(String),
    IntLit(u128),
    FloatLit(f64),
    // Punctuation
    Semi,
    Comma,
    Colon,
    ColonColon,
    Dot,
    Arrow,
    LParen,
    RParen,
    LBrace,
    RBrace,
    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Eq,
    Bang,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

pub fn lex_file(file: &str, src: &str, bag: &mut DiagnosticBag) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut invalid_count = 0usize;
    let max_lex_errors = bag.limits().max_diagnostics.saturating_mul(2).max(32);

    while i < len {
        let b = bytes[i];
        // Skip ASCII whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `// ...`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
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
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-SYNTAX",
                    "parse",
                    "unterminated block comment",
                    SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: len,
                    },
                    "close the block comment with `*/`",
                );
                diag.anchor = Some("lex:unterminated_block_comment".to_owned());
                bag.push_boxed(diag);
            }
            continue;
        }

        // Identifiers & keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let text = &src[start..i];
            let kind = match text {
                "module" => TokenKind::Module,
                "import" => TokenKind::Import,
                "pub" => TokenKind::Pub,
                "struct" => TokenKind::Struct,
                "fn" => TokenKind::Fn,
                "let" => TokenKind::Let,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "return" => TokenKind::Return,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                _ => TokenKind::Ident(text.to_owned()),
            };
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }

        // Integer & float literals
        if b.is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let is_float = i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit();
            if is_float {
                i += 1;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let text = &src[start..i];
                match text.parse::<f64>() {
                    Ok(v) if v.is_finite() => tokens.push(Token {
                        kind: TokenKind::FloatLit(v),
                        span: start..i,
                    }),
                    _ => {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-SYNTAX",
                            "parse",
                            format!("invalid floating-point literal `{text}`"),
                            SourceSpan {
                                file: file.to_owned(),
                                start,
                                end: i,
                            },
                            "use a finite decimal f64 literal",
                        );
                        diag.anchor = Some(format!("lex:float:{text}"));
                        bag.push_boxed(diag);
                        tokens.push(Token {
                            kind: TokenKind::FloatLit(0.0),
                            span: start..i,
                        });
                    }
                }
            } else {
                let text = &src[start..i];
                match text.parse::<u128>() {
                    Ok(v) => tokens.push(Token {
                        kind: TokenKind::IntLit(v),
                        span: start..i,
                    }),
                    Err(_) => {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-SYNTAX",
                            "parse",
                            format!("integer literal out of range: `{text}`"),
                            SourceSpan {
                                file: file.to_owned(),
                                start,
                                end: i,
                            },
                            "use an integer literal within 64-bit signed bounds",
                        );
                        diag.anchor = Some(format!("lex:int:{text}"));
                        bag.push_boxed(diag);
                        tokens.push(Token {
                            kind: TokenKind::IntLit(0),
                            span: start..i,
                        });
                    }
                }
            }
            continue;
        }

        // Two-character tokens
        let start = i;
        if i + 1 < len {
            let pair = (b, bytes[i + 1]);
            let two = match pair {
                (b':', b':') => Some(TokenKind::ColonColon),
                (b'-', b'>') => Some(TokenKind::Arrow),
                (b'=', b'=') => Some(TokenKind::EqEq),
                (b'!', b'=') => Some(TokenKind::NotEq),
                (b'<', b'=') => Some(TokenKind::LtEq),
                (b'>', b'=') => Some(TokenKind::GtEq),
                (b'&', b'&') => Some(TokenKind::AndAnd),
                (b'|', b'|') => Some(TokenKind::OrOr),
                _ => None,
            };
            if let Some(kind) = two {
                i += 2;
                tokens.push(Token {
                    kind,
                    span: start..i,
                });
                continue;
            }
        }

        // Single-character tokens
        let single = match b {
            b';' => Some(TokenKind::Semi),
            b',' => Some(TokenKind::Comma),
            b':' => Some(TokenKind::Colon),
            b'.' => Some(TokenKind::Dot),
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'=' => Some(TokenKind::Eq),
            b'!' => Some(TokenKind::Bang),
            _ => None,
        };
        if let Some(kind) = single {
            i += 1;
            tokens.push(Token {
                kind,
                span: start..i,
            });
            continue;
        }

        // Invalid character: advance strictly by one UTF-8 scalar value and report bounded diagnostic.
        let ch = src[i..].chars().next().unwrap_or('\0');
        let ch_len = ch.len_utf8().max(1);
        i += ch_len;
        if invalid_count < max_lex_errors {
            invalid_count += 1;
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-SYNTAX",
                "parse",
                format!("unexpected character `{}`", ch.escape_default()),
                SourceSpan {
                    file: file.to_owned(),
                    start,
                    end: i,
                },
                "remove the unexpected character or replace it with valid minilang/0.1 syntax",
            );
            diag.anchor = Some(format!("lex:char:{invalid_count}"));
            bag.push_boxed(diag);
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: len..len,
    });
    tokens
}

/// Leniently scans top-level `import <ident>;` declarations for dependency graph extraction.
/// Never fails on downstream syntax errors so `compile_unit` can still report full diagnostics.
pub fn scan_imports(file: &str, src: &str) -> Vec<(String, Range<usize>)> {
    let mut dummy = DiagnosticBag::default();
    let tokens = lex_file(file, src, &mut dummy);
    let mut out = Vec::new();
    let mut idx = 0usize;
    let n = tokens.len();

    // Optional `module <ident>;`
    if idx < n && tokens[idx].kind == TokenKind::Module {
        idx += 1;
        if idx < n && matches!(tokens[idx].kind, TokenKind::Ident(_)) {
            idx += 1;
        }
        if idx < n && tokens[idx].kind == TokenKind::Semi {
            idx += 1;
        }
    }

    while idx < n {
        match &tokens[idx].kind {
            TokenKind::Import => {
                let start = tokens[idx].span.start;
                idx += 1;
                if idx < n {
                    if let TokenKind::Ident(name) = &tokens[idx].kind {
                        let mut end = tokens[idx].span.end;
                        let mod_name = name.clone();
                        idx += 1;
                        if idx < n && tokens[idx].kind == TokenKind::Semi {
                            end = tokens[idx].span.end;
                            idx += 1;
                        }
                        out.push((mod_name, start..end));
                        continue;
                    }
                }
                // Skip malformed import to next `;` or item keyword
                while idx < n
                    && !matches!(
                        tokens[idx].kind,
                        TokenKind::Semi
                            | TokenKind::Import
                            | TokenKind::Pub
                            | TokenKind::Fn
                            | TokenKind::Struct
                            | TokenKind::Eof
                    )
                {
                    idx += 1;
                }
                if idx < n && tokens[idx].kind == TokenKind::Semi {
                    idx += 1;
                }
            }
            TokenKind::Semi => {
                idx += 1;
            }
            _ => break,
        }
    }

    out
}
