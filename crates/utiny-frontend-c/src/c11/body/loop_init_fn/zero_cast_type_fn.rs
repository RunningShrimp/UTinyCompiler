//! r18-c65: cast type-name recognition for the loop guard's zero proof.
//!
//! A cast is accepted only when its parenthesized prefix is unmistakably a
//! type-name: builtin/extension declaration specifiers, or a visible typedef
//! that is not shadowed by locals, globals, enumerators, functions, or body
//! declarations, followed by pointer qualifiers and abstract declarators.
//! Abstract function-pointer declarators such as `void (*)(void)` and
//! `int (*)(int, void *)` are supported; a bare identifier or an arbitrary
//! parenthesized identifier is never a cast type.

use super::super::loop_decl_scan_fn::skip_prefix_group;
use super::super::loop_syntax_scan_fn::tok_sym;
use super::super::*;

pub(super) fn is_cast_type(
    toks: &[Token],
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> bool {
    let end = toks.len();
    let Some(spec_end) = parse_type_specifiers(toks, end, lowerer, declared) else {
        return false;
    };
    parse_abstract_declarator(toks, spec_end, end).is_some_and(|i| i == end)
}

fn parse_type_specifiers(
    toks: &[Token],
    end: usize,
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> Option<usize> {
    let mut i = 0;
    let mut saw_base = false;
    while i < end {
        i = skip_attrs(toks, i, end);
        if i >= end {
            break;
        }
        let tok = toks.get(i)?;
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
                    let close = matching_paren_close(toks, i + 1, end)?;
                    if close <= i + 2 {
                        return None;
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
                        let close = matching_paren_close(toks, i + 1, end)?;
                        if close <= i + 2 || !is_cast_type(&toks[i + 2..close], lowerer, declared) {
                            return None;
                        }
                        saw_base = true;
                        i = close + 1;
                    } else {
                        i += 1;
                    }
                }
                _ => return None,
            },
            TokenKind::Symbol(s) if s == "*" || s == "(" => break,
            TokenKind::Ident(name) => {
                if saw_base || !is_unshadowed_typedef(name, lowerer, declared) {
                    return None;
                }
                saw_base = true;
                i += 1;
            }
            _ => return None,
        }
    }
    if saw_base { Some(i) } else { None }
}

/// Parses pointer qualifiers followed optionally by an abstract declarator.
/// The only parenthesized form accepted after a base type is a declarator
/// such as `(*)` (optionally followed by a parameter list), so `void (*)()`
/// and `int (*)(int, void *)` are types while `(int (expr))` is not.
fn parse_abstract_declarator(toks: &[Token], mut i: usize, end: usize) -> Option<usize> {
    loop {
        i = skip_attrs(toks, i, end);
        if i < end && tok_sym(&toks[i], "*") {
            i += 1;
            i = skip_attrs(toks, i, end);
            while i < end && is_pointer_qualifier(toks, i, end) {
                i += 1;
                i = skip_attrs(toks, i, end);
            }
        } else {
            break;
        }
    }
    if i >= end || !tok_sym(&toks[i], "(") {
        return Some(i);
    }
    let close = matching_paren_close(toks, i, end)?;
    if close <= i + 1 {
        return None;
    }
    let inner_end = parse_abstract_declarator(toks, i + 1, close)?;
    if inner_end != close {
        return None;
    }
    i = close + 1;
    while i < end {
        i = skip_attrs(toks, i, end);
        if i < end && tok_sym(&toks[i], "(") {
            let pclose = matching_paren_close(toks, i, end)?;
            if !is_parameter_list(&toks[i + 1..pclose]) {
                return None;
            }
            i = pclose + 1;
        } else {
            break;
        }
    }
    Some(i)
}

fn skip_attrs(toks: &[Token], mut i: usize, end: usize) -> usize {
    while let Some(next) = skip_prefix_group(toks, i, end) {
        if next <= i {
            break;
        }
        i = next;
    }
    i
}

fn is_pointer_qualifier(toks: &[Token], i: usize, end: usize) -> bool {
    match toks.get(i).map(|t| &t.kind) {
        Some(TokenKind::Keyword(k)) if matches!(k.as_str(), "const" | "volatile" | "restrict") => {
            true
        }
        Some(TokenKind::Keyword(k)) if k == "_Atomic" => !toks
            .get(i + 1)
            .filter(|_| i + 1 < end)
            .is_some_and(|t| tok_sym(t, "(")),
        _ => false,
    }
}

fn is_parameter_list(toks: &[Token]) -> bool {
    if toks.is_empty() {
        return true;
    }
    let mut depth = 0usize;
    let mut segment_len = 0usize;
    for (idx, tok) in toks.iter().enumerate() {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" || s == "[" || s == "{" => {
                depth += 1;
                segment_len += 1;
            }
            TokenKind::Symbol(s) if s == ")" || s == "]" || s == "}" => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
                segment_len += 1;
            }
            TokenKind::Symbol(s) if s == "," && depth == 0 => {
                if segment_len == 0 {
                    return false;
                }
                segment_len = 0;
            }
            TokenKind::Symbol(s) if s == "..." && depth == 0 => {
                if segment_len != 0 || idx + 1 != toks.len() {
                    return false;
                }
                segment_len = 1;
            }
            _ => segment_len += 1,
        }
    }
    depth == 0 && segment_len > 0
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
        && env.lookup_enum_const(name).is_none()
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

pub(super) fn matching_paren_close(toks: &[Token], open: usize, end: usize) -> Option<usize> {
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
