//! r18-c64 sound zero-constant recognition for the loop guard proof.
//!
//! A zero RHS may be an integer/char literal, a C23 `false`/`nullptr`
//! keyword, or a cast of a zero constant.  A cast is accepted only when its
//! parenthesized prefix is unmistakably a type-name: a builtin/extension type
//! specifier sequence, or a visible typedef that is not shadowed by locals,
//! globals, enumerators, functions or body declarations.  A bare identifier or
//! an arbitrary parenthesized identifier is never a cast, so `(nonzero)(0)`,
//! `(fp)(0)` and `(int)(nonzero)(0)` cannot discharge the proof.

use super::super::loop_decl_scan_fn::skip_prefix_group;
use super::super::loop_syntax_scan_fn::tok_sym;
use super::super::*;

pub(super) fn is_zero_tokens(
    toks: &[Token],
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> bool {
    let mut s = toks;
    loop {
        if s.len() >= 2
            && tok_sym(&s[0], "(")
            && matching_paren_close(s, 0, s.len()) == Some(s.len() - 1)
        {
            s = &s[1..s.len() - 1];
            continue;
        }
        break;
    }
    if s.is_empty() {
        return false;
    }
    if s.len() == 1 {
        return match &s[0].kind {
            TokenKind::IntLit(lit) => lit_is_zero(lit),
            TokenKind::CharLit(v) => *v == 0,
            TokenKind::Keyword(k) => k == "false" || k == "nullptr",
            _ => false,
        };
    }
    if tok_sym(&s[0], "(")
        && let Some(close) = matching_paren_close(s, 0, s.len())
        && close + 1 < s.len()
        && is_cast_type(&s[1..close], lowerer, declared)
    {
        return is_zero_tokens(&s[close + 1..], lowerer, declared);
    }
    false
}

fn is_cast_type(
    toks: &[Token],
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> bool {
    let end = toks.len();
    let mut i = 0;
    let mut saw_base = false;
    while i < end {
        if let Some(next) = skip_prefix_group(toks, i, end) {
            if next > i {
                i = next;
                continue;
            }
        }
        let Some(tok) = toks.get(i) else {
            break;
        };
        match &tok.kind {
            TokenKind::Keyword(k) => match k.as_str() {
                "const" | "volatile" | "restrict" => i += 1,
                "void" | "char" | "short" | "int" | "long" | "float" | "double" | "signed"
                | "unsigned" | "_Bool" | "bool" | "_Complex" | "_Imaginary" | "__int128"
                | "__uint128" => {
                    saw_base = true;
                    i += 1;
                }
                "_BitInt" | "typeof" | "typeof_unqual" => {
                    let Some(close) = matching_paren_close(toks, i + 1, end) else {
                        return false;
                    };
                    if close <= i + 2 {
                        return false;
                    }
                    saw_base = true;
                    i = close + 1;
                }
                "struct" | "union" | "enum" => {
                    let mut j = i + 1;
                    if matches!(
                        toks.get(j),
                        Some(Token {
                            kind: TokenKind::Ident(_),
                            ..
                        })
                    ) {
                        j += 1;
                    }
                    saw_base = true;
                    i = j;
                }
                "_Atomic" => {
                    if toks
                        .get(i + 1)
                        .filter(|_| i + 1 < end)
                        .is_some_and(|t| tok_sym(t, "("))
                    {
                        let Some(close) = matching_paren_close(toks, i + 1, end) else {
                            return false;
                        };
                        if close <= i + 2 || !is_cast_type(&toks[i + 2..close], lowerer, declared) {
                            return false;
                        }
                        saw_base = true;
                        i = close + 1;
                    } else {
                        i += 1;
                    }
                }
                _ => return false,
            },
            TokenKind::Symbol(s) if s == "*" => break,
            TokenKind::Ident(name) => {
                if saw_base || !is_unshadowed_typedef(name, lowerer, declared) {
                    return false;
                }
                saw_base = true;
                i += 1;
            }
            _ => return false,
        }
    }
    if !saw_base {
        return false;
    }
    while i < end {
        if let Some(next) = skip_prefix_group(toks, i, end) {
            if next > i {
                i = next;
                continue;
            }
        }
        let Some(tok) = toks.get(i) else {
            break;
        };
        if tok_sym(tok, "*") {
            i += 1;
            while i < end {
                if let Some(next) = skip_prefix_group(toks, i, end) {
                    if next > i {
                        i = next;
                        continue;
                    }
                }
                let Some(tok) = toks.get(i) else {
                    break;
                };
                match &tok.kind {
                    TokenKind::Keyword(k)
                        if matches!(k.as_str(), "const" | "volatile" | "restrict") =>
                    {
                        i += 1;
                    }
                    TokenKind::Keyword(k)
                        if k == "_Atomic"
                            && !toks
                                .get(i + 1)
                                .filter(|_| i + 1 < end)
                                .is_some_and(|t| tok_sym(t, "(")) =>
                    {
                        i += 1;
                    }
                    _ => break,
                }
            }
            continue;
        }
        match &tok.kind {
            TokenKind::Keyword(k) if matches!(k.as_str(), "const" | "volatile" | "restrict") => {
                i += 1;
            }
            TokenKind::Keyword(k)
                if k == "_Atomic"
                    && !toks
                        .get(i + 1)
                        .filter(|_| i + 1 < end)
                        .is_some_and(|t| tok_sym(t, "(")) =>
            {
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

fn is_unshadowed_typedef(
    name: &str,
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> bool {
    let env = &*lowerer.env;
    let visible_typedef = env.typedefs.contains_key(name)
        || env
            .local_typedef_scopes
            .iter()
            .rev()
            .any(|scope| scope.contains_key(name));
    if !visible_typedef || declared.contains(name) {
        return false;
    }
    lowerer.find_local(name).is_none()
        && !env
            .local_type_scopes
            .iter()
            .any(|scope| scope.contains_key(name))
        && !env.global_var_types.contains_key(name)
        && !env.enum_consts.contains_key(name)
        && !env.constexpr_vals.contains_key(name)
        && !env.fn_signatures.contains_key(name)
        && !env.block_extern_fns.contains_key(name)
        && !lowerer
            .block_fn_scopes
            .iter()
            .any(|scope| scope.contains_key(name))
        && !lowerer.visible.keys().any(|visible| *visible == name)
        && !lowerer.symbols.signatures.contains_key(name)
        && !lowerer.symbols.indices.contains_key(name)
        && !lowerer
            .symbols
            .globals
            .iter()
            .any(|global| global.name == name)
}

fn matching_paren_close(toks: &[Token], open: usize, end: usize) -> Option<usize> {
    if open >= end || !tok_sym(toks.get(open)?, "(") {
        return None;
    }
    let mut depth = 0usize;
    for (j, tok) in toks.iter().enumerate().take(end).skip(open) {
        if tok_sym(tok, "(") {
            depth += 1;
        } else if tok_sym(tok, ")") {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
    }
    None
}

fn lit_is_zero(lit: &str) -> bool {
    let t: String = lit
        .chars()
        .filter(|c| !matches!(c, 'u' | 'U' | 'l' | 'L' | '\''))
        .collect();
    let (radix, digits) = if let Some(d) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (16, d)
    } else if let Some(d) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        (2, d)
    } else if t.len() > 1 && t.starts_with('0') {
        (8, &t[1..])
    } else {
        (10, t.as_str())
    };
    digits.is_empty() || u128::from_str_radix(digits, radix).is_ok_and(|value| value == 0)
}
