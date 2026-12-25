//! r18-c64 declaration-statement recognition for the loop-carried scans.
//! Keyword starts use an exclusion rule instead of a type-keyword whitelist:
//! every statement-leading keyword that cannot begin an expression/control
//! statement is conservatively treated as a declaration/type start, so newer
//! or extension type keywords (`_BitInt`, `__uint128`, ...) cannot be missed.
//! Ident starts keep the existing typedef/storage recognition, and leading
//! `_Alignas(...)`, GNU `__attribute__((...))` and C23 `[[...]]` groups are
//! skipped; declarator names (including enum constants) are collected.

use super::loop_syntax_scan_fn::{skip_parens, tok_sym};
use super::*;

/// Statement-leading keywords that begin an expression or control statement
/// rather than a declaration.  Any other keyword is a type/declaration
/// specifier (explicitly including `_Static_assert`/`static_assert`).
fn is_expr_or_control_keyword(name: &str) -> bool {
    matches!(
        name,
        "if" | "else"
            | "while"
            | "for"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "return"
            | "goto"
            | "sizeof"
            | "_Alignof"
            | "alignof"
            | "_Generic"
            | "true"
            | "false"
            | "nullptr"
            | "__real__"
            | "__imag__"
            | "asm"
            | "__asm"
            | "__asm__"
            | "asm_inline"
    )
}

/// Recognizes an attribute/alignment prefix group at `i` and returns the
/// index just past it.
pub(super) fn skip_prefix_group(toks: &[Token], i: usize, end: usize) -> Option<usize> {
    let tok = toks.get(i).filter(|_| i < end)?;
    if let TokenKind::Ident(name) = &tok.kind
        && (name == "__attribute__" || name == "__attribute")
        && toks
            .get(i + 1)
            .filter(|_| i + 1 < end)
            .is_some_and(|t| tok_sym(t, "("))
    {
        return skip_parens(toks, i + 1, end);
    }
    if tok_sym(tok, "[")
        && toks
            .get(i + 1)
            .filter(|_| i + 1 < end)
            .is_some_and(|t| tok_sym(t, "["))
    {
        let mut j = i + 2;
        while j + 1 < end && j + 1 < toks.len() {
            if tok_sym(&toks[j], "]") && tok_sym(&toks[j + 1], "]") {
                return Some(j + 2);
            }
            j += 1;
        }
        return None;
    }
    if matches!(&tok.kind, TokenKind::Keyword(k) if k == "_Alignas" || k == "alignas")
        && toks
            .get(i + 1)
            .filter(|_| i + 1 < end)
            .is_some_and(|t| tok_sym(t, "("))
    {
        return skip_parens(toks, i + 1, end);
    }
    None
}

/// True when `name` is a visible typedef not shadowed by a local object; the
/// statement parser makes the same declaration-vs-expression decision for a
/// leading identifier.
fn is_visible_unshadowed_typedef(name: &str, env: &C11TypeEnv) -> bool {
    let declared = env.typedefs.contains_key(name)
        || env
            .local_typedef_scopes
            .iter()
            .rev()
            .any(|scope| scope.contains_key(name));
    declared
        && !env
            .local_type_scopes
            .iter()
            .any(|scope| scope.contains_key(name))
}

pub(super) fn looks_decl_start(toks: &[Token], start: usize, end: usize, env: &C11TypeEnv) -> bool {
    let mut i = start;
    while let Some(next) = skip_prefix_group(toks, i, end) {
        if next <= i {
            break;
        }
        i = next;
    }
    let Some(tok) = toks.get(i).filter(|_| i < end) else {
        return false;
    };
    match &tok.kind {
        TokenKind::Keyword(k) if !is_expr_or_control_keyword(k) => true,
        TokenKind::Ident(name) => {
            let Some(next) = toks.get(i + 1).filter(|_| i + 1 < end) else {
                return false;
            };
            match &next.kind {
                TokenKind::Ident(_) => true,
                TokenKind::Keyword(k) if !is_expr_or_control_keyword(k) => true,
                TokenKind::Symbol(s) if s == "*" => true,
                TokenKind::Symbol(s) if s == "(" => {
                    toks.get(i + 2)
                        .filter(|_| i + 2 < end)
                        .is_some_and(|t| tok_sym(t, "*"))
                        || is_visible_unshadowed_typedef(name, env)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Collects declarator identifiers from a declaration statement, skipping
/// initializer expressions after a top-level `=` so `int off = seen ? last`
/// does not mark `last` as declared inside the body.  Attribute and
/// `_Alignas(...)` groups are skipped so their internals are not declarators;
/// braces (enum and aggregate specifiers) are scanned so enum constants such
/// as `typedef enum { nullptr = 5 } E;` are collected.
pub(super) fn collect_decl_names(
    toks: &[Token],
    start: usize,
    end: usize,
    declared: &mut BTreeSet<String>,
) {
    let mut par = 0usize;
    let mut brk = 0usize;
    let mut brc = 0usize;
    let mut in_init = false;
    let limit = end.min(toks.len());
    let mut j = start;
    while j < limit {
        if let Some(next) = skip_prefix_group(toks, j, limit) {
            if next > j {
                j = next;
                continue;
            }
        }
        let tok = &toks[j];
        if let TokenKind::Keyword(k) = &tok.kind
            && matches!(
                k.as_str(),
                "typeof" | "typeof_unqual" | "_Alignof" | "alignof" | "sizeof" | "_Generic"
            )
            && toks
                .get(j + 1)
                .filter(|_| j + 1 < limit)
                .is_some_and(|t| tok_sym(t, "("))
            && let Some(after) = skip_parens(toks, j + 1, limit)
        {
            j = after;
            continue;
        }
        if par == 0 && brk == 0 && brc == 0 {
            if tok_sym(tok, "=") {
                in_init = true;
                j += 1;
                continue;
            }
            if tok_sym(tok, ",") {
                in_init = false;
                j += 1;
                continue;
            }
            if tok_sym(tok, ";") {
                break;
            }
        }
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => par += 1,
            TokenKind::Symbol(s) if s == ")" => par = par.saturating_sub(1),
            TokenKind::Symbol(s) if s == "[" => brk += 1,
            TokenKind::Symbol(s) if s == "]" => brk = brk.saturating_sub(1),
            TokenKind::Symbol(s) if s == "{" => brc += 1,
            TokenKind::Symbol(s) if s == "}" => brc = brc.saturating_sub(1),
            TokenKind::Ident(n) if !in_init => {
                declared.insert(n.clone());
            }
            _ => {}
        }
        j += 1;
    }
}
