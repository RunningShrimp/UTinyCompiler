//! Conservative definite-assignment scan over a braced loop body
//! (`r18 card 22`).  Only plain `name = expr` statements at structured
//! positions count; branches intersect, `return`/`break` terminate a path,
//! nested loops/switch are opaque fall-through, and `continue`/`goto` bail.

use super::loop_syntax_scan_fn::{
    matching_brace, skip_parens, skip_stmt, skip_to_semi, tok_kw, tok_sym,
};
use super::*;

struct StmtFlow {
    falls_through: bool,
    must: BTreeSet<String>,
}

pub(super) fn scan_loop_body(tokens: &[Token]) -> Option<LoopBodySummary> {
    for tok in tokens {
        if tok_kw(tok, "continue") || tok_kw(tok, "goto") {
            return None;
        }
    }
    let mut declared = BTreeSet::new();
    let (_, flow) = scan_seq(tokens, 0, tokens.len(), BTreeSet::new(), &mut declared)?;
    Some(LoopBodySummary {
        falls_through: flow.falls_through,
        must_assigned: flow.must,
        declared,
    })
}

fn scan_seq(
    toks: &[Token],
    mut i: usize,
    end: usize,
    mut must: BTreeSet<String>,
    declared: &mut BTreeSet<String>,
) -> Option<(usize, StmtFlow)> {
    let mut falls = true;
    while i < end && falls {
        let (ni, flow) = scan_stmt(toks, i, end, &must, declared)?;
        if ni <= i || ni > end {
            return None;
        }
        i = ni;
        falls = flow.falls_through;
        must = flow.must;
    }
    if falls && i != end {
        return None;
    }
    Some((
        i,
        StmtFlow {
            falls_through: falls,
            must,
        },
    ))
}

fn merge_flows(then_f: StmtFlow, else_f: StmtFlow) -> StmtFlow {
    match (then_f.falls_through, else_f.falls_through) {
        (true, true) => StmtFlow {
            falls_through: true,
            must: then_f.must.intersection(&else_f.must).cloned().collect(),
        },
        (true, false) => then_f,
        (false, true) => else_f,
        (false, false) => StmtFlow {
            falls_through: false,
            must: BTreeSet::new(),
        },
    }
}

fn scan_stmt(
    toks: &[Token],
    i: usize,
    end: usize,
    incoming: &BTreeSet<String>,
    declared: &mut BTreeSet<String>,
) -> Option<(usize, StmtFlow)> {
    let tok = toks.get(i)?;
    let plain = |must: BTreeSet<String>| StmtFlow {
        falls_through: true,
        must,
    };
    if tok_sym(tok, "{") {
        let close = matching_brace(toks, i, end)?;
        let (_, flow) = scan_seq(toks, i + 1, close, incoming.clone(), declared)?;
        return Some((close + 1, flow));
    }
    if tok_kw(tok, "if") {
        if !toks.get(i + 1).is_some_and(|t| tok_sym(t, "(")) {
            return None;
        }
        let after_cond = skip_parens(toks, i + 1, end)?;
        let (j, then_f) = scan_stmt(toks, after_cond, end, incoming, declared)?;
        if j < end && tok_kw(&toks[j], "else") {
            let (nj, else_f) = scan_stmt(toks, j + 1, end, incoming, declared)?;
            return Some((nj, merge_flows(then_f, else_f)));
        }
        let else_f = plain(incoming.clone());
        return Some((j, merge_flows(then_f, else_f)));
    }
    if tok_kw(tok, "while") || tok_kw(tok, "for") || tok_kw(tok, "switch") {
        if !toks.get(i + 1).is_some_and(|t| tok_sym(t, "(")) {
            return None;
        }
        let after_cond = skip_parens(toks, i + 1, end)?;
        let next = skip_stmt(toks, after_cond, end)?;
        return Some((next, plain(incoming.clone())));
    }
    if tok_kw(tok, "do") {
        let mut j = skip_stmt(toks, i + 1, end)?;
        if !toks.get(j).is_some_and(|t| tok_kw(t, "while")) {
            return None;
        }
        j = skip_parens(toks, j + 1, end)?;
        if !toks.get(j).is_some_and(|t| tok_sym(t, ";")) {
            return None;
        }
        return Some((j + 1, plain(incoming.clone())));
    }
    if tok_kw(tok, "return") || tok_kw(tok, "break") {
        let ni = skip_to_semi(toks, i, end)?;
        return Some((
            ni,
            StmtFlow {
                falls_through: false,
                must: BTreeSet::new(),
            },
        ));
    }
    if tok_kw(tok, "goto")
        || tok_kw(tok, "continue")
        || tok_kw(tok, "case")
        || tok_kw(tok, "default")
    {
        return None;
    }
    if matches!(&tok.kind, TokenKind::Ident(_)) && toks.get(i + 1).is_some_and(|t| tok_sym(t, ":"))
    {
        return None;
    }
    if tok_sym(tok, ";") {
        return Some((i + 1, plain(incoming.clone())));
    }
    if looks_decl_start(toks, i, end) {
        let ni = skip_to_semi(toks, i, end)?;
        collect_decl_names(toks, i, ni, declared);
        return Some((ni, plain(incoming.clone())));
    }
    let ni = skip_to_semi(toks, i, end)?;
    let mut must = incoming.clone();
    if let TokenKind::Ident(name) = &toks[i].kind
        && toks.get(i + 1).is_some_and(|t| tok_sym(t, "="))
    {
        must.insert(name.clone());
    }
    Some((ni, plain(must)))
}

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
            | "volatile"
            | "restrict"
            | "static"
            | "extern"
            | "auto"
            | "register"
            | "typeof"
            | "__typeof__"
            | "__typeof"
            | "_Atomic"
            | "__auto_type"
            | "_Static_assert"
            | "__int128"
    )
}

pub(super) fn looks_decl_start(toks: &[Token], i: usize, end: usize) -> bool {
    let Some(tok) = toks.get(i) else {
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
/// does not mark `last` as declared inside the body.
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
    for tok in &toks[start..end] {
        if par == 0 && brk == 0 && brc == 0 {
            if tok_sym(tok, "=") {
                in_init = true;
                continue;
            }
            if tok_sym(tok, ",") {
                in_init = false;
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
    }
}
