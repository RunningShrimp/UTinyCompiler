//! r18-c63 declaration-statement recognition for the loop-carried scans.
//! Covers storage/function specifiers, block-scope typedefs, `_Alignas(...)`,
//! leading GNU `__attribute__((...))` groups and C23 `[[...]]` attributes, and
//! collects enum constants declared inside the body.

use super::loop_syntax_scan_fn::{skip_parens, tok_sym};
use super::*;

fn decl_keyword(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "char"
            | "short"
            | "long"
            | "float"
            | "double"
            | "void"
            | "signed"
            | "unsigned"
            | "_Bool"
            | "bool"
            | "struct"
            | "union"
            | "enum"
            | "const"
            | "constexpr"
            | "volatile"
            | "restrict"
            | "static"
            | "extern"
            | "auto"
            | "register"
            | "typedef"
            | "inline"
            | "__inline"
            | "__inline__"
            | "_Noreturn"
            | "_Thread_local"
            | "thread_local"
            | "__thread"
            | "_Alignas"
            | "alignas"
            | "typeof"
            | "typeof_unqual"
            | "__typeof__"
            | "__typeof"
            | "_Atomic"
            | "__auto_type"
            | "auto_type"
            | "_Static_assert"
            | "static_assert"
            | "__int128"
            | "_Complex"
            | "_Imaginary"
            | "__extension__"
    )
}

/// Recognizes an attribute/alignment prefix group at `i` and returns the
/// index just past it.
fn skip_prefix_group(toks: &[Token], i: usize, end: usize) -> Option<usize> {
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

pub(super) fn looks_decl_start(toks: &[Token], start: usize, end: usize) -> bool {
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
        TokenKind::Keyword(k) if decl_keyword(k) => true,
        TokenKind::Ident(_) => {
            let Some(next) = toks.get(i + 1).filter(|_| i + 1 < end) else {
                return false;
            };
            match &next.kind {
                TokenKind::Ident(_) => true,
                TokenKind::Keyword(k) if decl_keyword(k) => true,
                TokenKind::Symbol(s) if s == "*" => true,
                TokenKind::Symbol(s) if s == "(" => toks
                    .get(i + 2)
                    .filter(|_| i + 2 < end)
                    .is_some_and(|t| tok_sym(t, "*")),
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
