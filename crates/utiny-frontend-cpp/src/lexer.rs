//! ISO C++20/23 Lexer with bounded error recovery (`SPEC-CPP-001`).

use std::ops::Range;
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- lex_number_fn ---
fn lex_number(src: &str, start: usize) -> (TokenKind, usize, Option<String>) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = start;

    // Hex / Binary integer
    if bytes[i] == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B') {
        let is_hex = matches!(bytes[i + 1], b'x' | b'X');
        let radix = if is_hex { 16 } else { 2 };
        i += 2;
        let digit_start = i;
        let mut clean = String::new();
        let mut prev_sep = false;
        let mut bad = false;
        while i < len {
            let b = bytes[i];
            if b == b'\'' {
                if prev_sep || clean.is_empty() {
                    bad = true;
                }
                prev_sep = true;
                i += 1;
                continue;
            }
            if b.is_ascii_alphanumeric() {
                let valid_digit = if is_hex {
                    b.is_ascii_hexdigit()
                } else {
                    b == b'0' || b == b'1'
                };
                if !valid_digit {
                    // Check if integer suffix starts here
                    if matches!(b, b'u' | b'U' | b'l' | b'L' | b'z' | b'Z') {
                        break;
                    }
                    bad = true;
                }
                prev_sep = false;
                clean.push(b as char);
                i += 1;
                continue;
            }
            break;
        }
        let (suffix, next_i) = parse_int_suffix(bytes, i);
        if bad || prev_sep || i == digit_start || clean.is_empty() {
            return (
                TokenKind::IntLit { value: 0, suffix },
                next_i,
                Some(format!("invalid numeric literal `{}`", &src[start..next_i])),
            );
        }
        match u128::from_str_radix(&clean, radix) {
            Ok(val) => return (TokenKind::IntLit { value: val, suffix }, next_i, None),
            Err(_) => {
                return (
                    TokenKind::IntLit { value: 0, suffix },
                    next_i,
                    Some(format!(
                        "numeric literal overflow `{}`",
                        &src[start..next_i]
                    )),
                );
            }
        }
    }

    // Decimal integer or float
    let mut is_float = false;
    let mut clean = String::new();
    let mut prev_sep = false;
    let mut bad = false;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_digit() {
            prev_sep = false;
            clean.push(b as char);
            i += 1;
        } else if b == b'\'' {
            if prev_sep || clean.is_empty() {
                bad = true;
            }
            prev_sep = true;
            i += 1;
        } else {
            break;
        }
    }
    if i < len && bytes[i] == b'.' {
        is_float = true;
        clean.push('.');
        i += 1;
        while i < len {
            let b = bytes[i];
            if b.is_ascii_digit() {
                prev_sep = false;
                clean.push(b as char);
                i += 1;
            } else if b == b'\'' {
                if prev_sep {
                    bad = true;
                }
                prev_sep = true;
                i += 1;
            } else {
                break;
            }
        }
    }
    if i < len && matches!(bytes[i], b'e' | b'E') {
        is_float = true;
        clean.push('e');
        i += 1;
        if i < len && matches!(bytes[i], b'+' | b'-') {
            clean.push(bytes[i] as char);
            i += 1;
        }
        let exp_start = i;
        while i < len {
            let b = bytes[i];
            if b.is_ascii_digit() {
                prev_sep = false;
                clean.push(b as char);
                i += 1;
            } else if b == b'\'' {
                prev_sep = true;
                i += 1;
            } else {
                break;
            }
        }
        if i == exp_start {
            bad = true;
        }
    }

    if is_float {
        let mut is_f32 = false;
        if i < len && matches!(bytes[i], b'f' | b'F') {
            is_f32 = true;
            i += 1;
        } else if i < len && matches!(bytes[i], b'l' | b'L') {
            i += 1;
        }
        if bad || prev_sep {
            return (
                TokenKind::FloatLit { value: 0.0, is_f32 },
                i,
                Some(format!("invalid floating literal `{}`", &src[start..i])),
            );
        }
        match clean.parse::<f64>() {
            Ok(v) => (TokenKind::FloatLit { value: v, is_f32 }, i, None),
            Err(_) => (
                TokenKind::FloatLit { value: 0.0, is_f32 },
                i,
                Some(format!("invalid floating literal `{}`", &src[start..i])),
            ),
        }
    } else {
        let (suffix, next_i) = parse_int_suffix(bytes, i);
        if bad || prev_sep {
            return (
                TokenKind::IntLit { value: 0, suffix },
                next_i,
                Some(format!("invalid integer literal `{}`", &src[start..next_i])),
            );
        }
        // Check octal
        let parsed = if clean.len() > 1 && clean.starts_with('0') {
            u128::from_str_radix(&clean[1..], 8)
        } else {
            clean.parse::<u128>()
        };
        match parsed {
            Ok(val) => (TokenKind::IntLit { value: val, suffix }, next_i, None),
            Err(_) => (
                TokenKind::IntLit { value: 0, suffix },
                next_i,
                Some(format!("invalid integer literal `{}`", &src[start..next_i])),
            ),
        }
    }
}

fn parse_int_suffix(bytes: &[u8], mut i: usize) -> (IntSuffix, usize) {
    let mut is_u = false;
    let mut l_cnt = 0_u8;
    while i < bytes.len() {
        match bytes[i] {
            b'u' | b'U' => {
                is_u = true;
                i += 1;
            }
            b'l' | b'L' => {
                l_cnt = l_cnt.saturating_add(1);
                i += 1;
            }
            b'z' | b'Z' => {
                l_cnt = l_cnt.max(1);
                i += 1;
            }
            _ => break,
        }
    }
    let suf = match (is_u, l_cnt) {
        (false, 0) => IntSuffix::None,
        (true, 0) => IntSuffix::U,
        (false, 1) => IntSuffix::L,
        (true, 1) => IntSuffix::UL,
        (false, _) => IntSuffix::LL,
        (true, _) => IntSuffix::ULL,
    };
    (suf, i)
}

// --- span ---
pub type Span = Range<usize>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntSuffix {
    None,
    U,
    L,
    UL,
    LL,
    ULL,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Kw(&'static str),
    IntLit { value: u128, suffix: IntSuffix },
    FloatLit { value: f64, is_f32: bool },
    CharLit(i8),
    StrLit(Vec<u8>),
    Sym(&'static str),
    FallthroughComment,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

fn match_keyword(word: &str) -> Option<&'static str> {
    Some(match word {
        "alignas" => "alignas",
        "alignof" => "alignof",
        "and" => "and",
        "asm" => "asm",
        "__asm__" => "asm",
        "__asm" => "asm",
        "auto" => "auto",
        "bool" => "bool",
        "break" => "break",
        "case" => "case",
        "catch" => "catch",
        "char" => "char",
        "char8_t" => "char8_t",
        "char16_t" => "char16_t",
        "char32_t" => "char32_t",
        "class" => "class",
        "co_await" => "co_await",
        "co_return" => "co_return",
        "co_yield" => "co_yield",
        "concept" => "concept",
        "const" => "const",
        "consteval" => "consteval",
        "constexpr" => "constexpr",
        "constinit" => "constinit",
        "const_cast" => "const_cast",
        "continue" => "continue",
        "decltype" => "decltype",
        "default" => "default",
        "delete" => "delete",
        "do" => "do",
        "double" => "double",
        "dynamic_cast" => "dynamic_cast",
        "else" => "else",
        "enum" => "enum",
        "explicit" => "explicit",
        "export" => "export",
        "extern" => "extern",
        "false" => "false",
        "float" => "float",
        "for" => "for",
        "friend" => "friend",
        "goto" => "goto",
        "if" => "if",
        "inline" => "inline",
        "int" => "int",
        "long" => "long",
        "mutable" => "mutable",
        "namespace" => "namespace",
        "new" => "new",
        "noexcept" => "noexcept",
        "not" => "not",
        "nullptr" => "nullptr",
        "operator" => "operator",
        "or" => "or",
        "private" => "private",
        "protected" => "protected",
        "public" => "public",
        "register" => "register",
        "reinterpret_cast" => "reinterpret_cast",
        "requires" => "requires",
        "return" => "return",
        "short" => "short",
        "signed" => "signed",
        "sizeof" => "sizeof",
        "static" => "static",
        "static_assert" => "static_assert",
        "static_cast" => "static_cast",
        "struct" => "struct",
        "switch" => "switch",
        "template" => "template",
        "this" => "this",
        "thread_local" => "thread_local",
        "throw" => "throw",
        "true" => "true",
        "try" => "try",
        "typedef" => "typedef",
        "typeid" => "typeid",
        "typename" => "typename",
        "union" => "union",
        "unsigned" => "unsigned",
        "using" => "using",
        "virtual" => "virtual",
        "void" => "void",
        "volatile" => "volatile",
        "wchar_t" => "wchar_t",
        "while" => "while",
        _ => return None,
    })
}

fn syntax_err(file: &str, span: Span, msg: impl Into<String>) -> Diagnostic {
    *Diagnostic::user_source_with_span(
        "E-CPP-SYNTAX",
        "parse",
        msg,
        SourceSpan {
            file: file.to_owned(),
            start: span.start,
            end: span.end,
        },
        "fix the C++20 lexical syntax error",
    )
}

// --- tokenize_fn ---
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

fn string_or_char_prefix_len(bytes: &[u8], i: usize) -> Option<usize> {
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

// --- try_lex_raw_string_fn ---
fn try_lex_raw_string(src: &str, i: usize) -> Option<(Vec<u8>, usize)> {
    let bytes = src.as_bytes();
    let r_pos = if bytes.get(i) == Some(&b'R') && bytes.get(i + 1) == Some(&b'"') {
        i
    } else if bytes.get(i..i + 4) == Some(b"u8R\"") {
        i + 2
    } else if bytes
        .get(i..i + 3)
        .is_some_and(|s| matches!(s[0], b'u' | b'U' | b'L') && s[1] == b'R' && s[2] == b'"')
    {
        i + 1
    } else {
        return None;
    };
    let delim_start = r_pos + 2;
    let mut j = delim_start;
    while j < bytes.len() && bytes[j] != b'(' {
        if bytes[j].is_ascii_whitespace() || bytes[j] == b')' || bytes[j] == b'\\' {
            return None;
        }
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b'(' {
        return None;
    }
    let delim = &src[delim_start..j];
    let content_start = j + 1;
    let closing = format!("){delim}\"");
    let rest = &src[content_start..];
    if let Some(rel_end) = rest.find(&closing) {
        let content_end = content_start + rel_end;
        let next_i = content_end + closing.len();
        return Some((rest.as_bytes()[..rel_end].to_vec(), next_i));
    }
    Some((rest.as_bytes().to_vec(), bytes.len()))
}

fn lex_escape(bytes: &[u8], i: usize) -> (u8, usize) {
    if i >= bytes.len() {
        return (0, i);
    }
    match bytes[i] {
        b'n' => (b'\n', i + 1),
        b'r' => (b'\r', i + 1),
        b't' => (b'\t', i + 1),
        b'\\' => (b'\\', i + 1),
        b'\'' => (b'\'', i + 1),
        b'"' => (b'"', i + 1),
        b'a' => (0x07, i + 1),
        b'b' => (0x08, i + 1),
        b'f' => (0x0c, i + 1),
        b'v' => (0x0b, i + 1),
        b'?' => (b'?', i + 1),
        b'x' => {
            let mut j = i + 1;
            let mut val = 0_u32;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                val = (val << 4) | hex_val(bytes[j]);
                j += 1;
            }
            (val as u8, j)
        }
        b'0'..=b'7' => {
            let mut j = i;
            let mut val = 0_u32;
            let mut cnt = 0;
            while j < bytes.len() && cnt < 3 && (b'0'..=b'7').contains(&bytes[j]) {
                val = (val << 3) | u32::from(bytes[j] - b'0');
                j += 1;
                cnt += 1;
            }
            (val as u8, j)
        }
        other => (other, i + 1),
    }
}

fn hex_val(b: u8) -> u32 {
    match b {
        b'0'..=b'9' => u32::from(b - b'0'),
        b'a'..=b'f' => u32::from(b - b'a' + 10),
        b'A'..=b'F' => u32::from(b - b'A' + 10),
        _ => 0,
    }
}

fn lex_string_lit(bytes: &[u8], start: usize) -> (Vec<u8>, usize, bool) {
    let mut out = Vec::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return (out, i + 1, true);
        }
        if b == b'\n' {
            return (out, i, false);
        }
        if b == b'\\' {
            let (esc, next_i) = lex_escape(bytes, i + 1);
            out.push(esc);
            i = next_i;
            continue;
        }
        out.push(b);
        i += 1;
    }
    (out, i, false)
}

fn lex_char_lit(bytes: &[u8], start: usize) -> (i8, usize, bool) {
    let mut i = start + 1;
    if i >= bytes.len() || bytes[i] == b'\'' || bytes[i] == b'\n' {
        if i < bytes.len() && bytes[i] == b'\'' {
            i += 1;
        }
        return (0, i, false);
    }
    let ch = if bytes[i] == b'\\' {
        let (esc, next_i) = lex_escape(bytes, i + 1);
        i = next_i;
        esc as i8
    } else {
        let c = bytes[i] as i8;
        i += 1;
        c
    };
    if i < bytes.len() && bytes[i] == b'\'' {
        return (ch, i + 1, true);
    }
    while i < bytes.len() && bytes[i] != b'\'' && bytes[i] != b'\n' {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\'' {
        i += 1;
    }
    (ch, i, false)
}
