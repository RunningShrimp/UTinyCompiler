use super::*;

pub(super) fn restore_tokens(source: &str, spans: TokenSpans) -> Option<Vec<Token>> {
    let mut out = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        let text = source.get(start..end)?;
        if text == "__extension__" {
            continue;
        }
        let first = *text.as_bytes().first()?;
        let kind = if first == b'\'' {
            TokenKind::CharLit(decode_char_literal(text)?)
        } else if first.is_ascii_digit() || (first == b'.' && text.len() > 1) {
            if is_float_text(text) {
                TokenKind::FloatLit(text.to_owned())
            } else {
                TokenKind::IntLit(text.to_owned())
            }
        } else if first.is_ascii_alphabetic() || first == b'_' {
            let canonical = canonical_keyword(text);
            if canonical.is_some() || is_keyword(text) {
                TokenKind::Keyword(canonical.unwrap_or(text).to_owned())
            } else {
                TokenKind::Ident(text.to_owned())
            }
        } else {
            TokenKind::Symbol(text.to_owned())
        };
        out.push(Token {
            kind,
            span: start..end,
        });
    }
    Some(out)
}

pub(super) fn is_float_text(text: &str) -> bool {
    if text.starts_with("0x") || text.starts_with("0X") {
        text.contains('.') || text.contains(['p', 'P'])
    } else {
        text.contains('.') || text.contains(['e', 'E']) || text.ends_with(['f', 'F', 'i', 'I'])
    }
}

pub(super) fn decode_char_literal(text: &str) -> Option<i32> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    if let Some(rest) = inner.strip_prefix('\\') {
        let val = match rest {
            "n" => b'\n' as i32,
            "r" => b'\r' as i32,
            "t" => b'\t' as i32,
            "a" => 0x07,
            "b" => 0x08,
            "f" => 0x0c,
            "v" => 0x0b,
            "e" => 0x1b,
            "0" => 0,
            "\\" => b'\\' as i32,
            "'" => b'\'' as i32,
            "\"" => b'"' as i32,
            "?" => b'?' as i32,
            _ if rest.starts_with('x') => i32::from_str_radix(&rest[1..], 16).ok()?,
            _ if rest.bytes().all(|b| matches!(b, b'0'..=b'7')) && !rest.is_empty() => {
                i32::from_str_radix(rest, 8).ok()?
            }
            _ => return None,
        };
        Some(val)
    } else {
        let mut chars = inner.chars();
        let ch = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Some(ch as i32)
    }
}

/// Counts the top-level brace-initializer items. Commas inside parentheses
/// or brackets (`offsetof(struct S1, b)`, subscripts, compound literals)
/// are not item separators (clang 21.1.8 `-std=gnu11` x86_64 2026-12-18:
/// `unsigned long v[] = { offsetof(struct S1, b) }` folds sizeof(v) == 8,
/// one item).
pub(super) fn count_brace_init_items(tokens: &[Token]) -> usize {
    // W5-R (C11 6.4.5p4 + 6.7.9p15): a bare string-literal RUN (optionally
    // brace-wrapped, no non-string token inside) fills a `char` array of
    // merged decoded bytes + NUL; r6 took the first literal only (3, or 1
    // at file scope).
    let body = match (tokens.first(), tokens.last()) {
        (
            Some(Token {
                kind: TokenKind::Symbol(a),
                ..
            }),
            Some(Token {
                kind: TokenKind::Symbol(b),
                ..
            }),
        ) if a == "{" && b == "}" && tokens.len() >= 2 => &tokens[1..tokens.len() - 1],
        _ => tokens,
    };
    let run_only = !body.is_empty()
        && body
            .iter()
            .all(|t| matches!(t.kind, TokenKind::StringLit(_)));
    if run_only {
        let total: usize = body
            .iter()
            .map(|t| match &t.kind {
                TokenKind::StringLit(b) => b.len(),
                _ => 0,
            })
            .sum();
        return total + 1;
    }
    if !matches!(tokens.first(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        return 1;
    }
    let mut depth = 0usize;
    let mut paren_depth = 0usize;
    let mut items = 0usize;
    let mut saw_token = false;
    for tok in tokens {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => {
                depth += 1;
                if depth > 1 {
                    saw_token = true;
                }
            }
            TokenKind::Symbol(s) if s == "(" || s == "[" => paren_depth += 1,
            TokenKind::Symbol(s) if s == ")" || s == "]" => {
                paren_depth = paren_depth.saturating_sub(1);
            }
            TokenKind::Symbol(s) if s == "}" => {
                if depth == 1 && saw_token {
                    items += 1;
                    saw_token = false;
                }
                depth = depth.saturating_sub(1);
            }
            TokenKind::Symbol(s) if s == "," && depth == 1 && paren_depth == 0 => {
                if saw_token {
                    items += 1;
                    saw_token = false;
                }
            }
            _ => {
                if depth >= 1 {
                    saw_token = true;
                }
            }
        }
    }
    items
}

pub(super) fn tokenize(source: &str, file: &str) -> C11Result<Vec<Token>> {
    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    let mut steps = bag.limits().max_recovery_steps;
    let tokens = tokenize_bag(source, file, &mut bag, &mut steps);
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(tokens)
}

pub(super) fn is_keyword(word: &str) -> bool {
    is_keyword_for_mode(word, CStandardMode::C11)
}

/// Canonical C keyword behind a GNU double-underscore spelling. Real kernel
/// headers typedef the fixed-width types as `typedef __signed__ char __s8;`,
/// so the GNU spellings must tokenize as their canonical keywords; the
/// parser only matches canonical names.
pub(super) fn canonical_keyword(word: &str) -> Option<&'static str> {
    match word {
        "__signed__" | "__signed" => Some("signed"),
        "__const__" => Some("const"),
        "__volatile__" => Some("volatile"),
        // GNU `__inline` (kernel asm/alternative.h expands `asm_inline` to
        // `asm __inline volatile(...)` at segment.h vdso_read_cpunode).
        "__inline__" | "__inline" => Some("inline"),
        "__alignof__" | "__alignof" => Some("_Alignof"),
        "__typeof__" | "__typeof" => Some("typeof"),
        // GNU `__typeof_unqual__` (kernel rwonce.h READ_ONCE family expands
        // to it through __unqual_scalar_typeof under CC_HAS_TYPEOF_UNQUAL).
        "__typeof_unqual__" | "__typeof_unqual" => Some("typeof_unqual"),
        // GNU `__auto_type` (include/linux/compiler_types.h:30 `# define
        // auto __auto_type`; minmax.h:92/132): canonical spelling
        // `auto_type` (AC-STD-NATIVE-14).
        "__auto_type" => Some("auto_type"),
        _ => None,
    }
}

pub(super) fn is_keyword_for_mode(word: &str, mode: CStandardMode) -> bool {
    let base = matches!(
        word,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
            | "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_Bool"
            | "_Complex"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
            | "__real__"
            | "__imag__"
    );
    if base {
        return true;
    }
    if matches!(mode, CStandardMode::C11Native) {
        // GNU dialect asm keywords (`c11-native/0.5`); `asm_inline` covers the
        // kernel spelling when its compatibility macro is not in scope.
        return matches!(
            word,
            "asm"
                | "__asm__"
                | "__asm"
                | "asm_inline"
                | "__volatile__"
                | "__int128"
                | "__uint128"
                // GNU `typeof` spellings: the kernel writes bare `typeof` in
                // __same_type and friends regardless of the C dialect.
                | "typeof"
                | "typeof_unqual"
                // GNU `__auto_type` canonical form; the
                // double-underscore spelling is also mapped for
                // every profile via `canonical_keyword`.
                | "auto_type"
        );
    }
    mode.is_c23()
        && matches!(
            word,
            "bool"
                | "true"
                | "false"
                | "nullptr"
                | "alignas"
                | "alignof"
                | "static_assert"
                | "constexpr"
                | "typeof"
                | "typeof_unqual"
                | "_BitInt"
                | "thread_local"
        )
        // GNU `typeof` spellings: the kernel writes bare `typeof` in
        // __same_type and friends regardless of the C dialect.
        || (mode == CStandardMode::C11Native && matches!(word, "typeof" | "typeof_unqual"))
}

pub(super) fn tokenize_bag(
    source: &str,
    file: &str,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token> {
    tokenize_bag_with_mode(source, file, CStandardMode::C11, bag, recovery_steps)
}
