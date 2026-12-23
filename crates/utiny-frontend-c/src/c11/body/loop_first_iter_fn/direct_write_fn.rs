//! r18-c79: direct-variable-write detection for the first-iteration alias
//! proof.  Only evaluated writes that change the value of a watched local
//! count: parenthesized/direct assignments, inc/dec, and address-taking.
//! Writes through pointer members/indexes/dereferences and calls leave the
//! pointer local's value unchanged, and unevaluated `sizeof`/`_Alignof`/
//! `typeof` operands never execute.

use super::super::guard_match_fn::guard_lvalue_cast_fn::is_unary_amp;
use super::super::loop_init_fn::guard_token_fn::ASSIGN_OPS;
use super::super::loop_syntax_scan_fn::{skip_parens, tok_kw, tok_sym};
use super::super::*;
use super::direct_operand_fn::{
    direct_lvalue_before, direct_operand_after, postfix_operand_before,
};

pub(super) fn tokens_write_direct(
    toks: &[Token],
    lo: usize,
    hi: usize,
    names: &BTreeSet<String>,
) -> bool {
    let mut hit = false;
    for_each_direct_write(toks, lo, hi, |name| {
        if names.contains(name) {
            hit = true;
        }
    });
    hit
}

/// Every direct-variable write target in an evaluated token range: plain or
/// compound assignment, prefix/postfix inc/dec, and address-taking (`&name`).
pub(super) fn tokens_written_names(toks: &[Token], lo: usize, hi: usize) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for_each_direct_write(toks, lo, hi, |name| {
        out.insert(name.to_owned());
    });
    out
}

fn for_each_direct_write(toks: &[Token], lo: usize, hi: usize, mut f: impl FnMut(&str)) {
    let end = hi.min(toks.len());
    let mut i = lo;
    while i < end {
        let tok = &toks[i];
        if is_unevaluated_keyword(tok)
            && let Some(after) = skip_unevaluated_operand(toks, i, end)
        {
            i = after;
            continue;
        }
        let TokenKind::Symbol(s) = &tok.kind else {
            i += 1;
            continue;
        };
        match s.as_str() {
            op if ASSIGN_OPS.contains(&op) => {
                if let Some(n) = direct_lvalue_before(toks, lo, i) {
                    f(&n);
                }
            }
            "<<" | ">>" if i + 1 < end && tok_sym(&toks[i + 1], "=") => {
                if let Some(n) = direct_lvalue_before(toks, lo, i) {
                    f(&n);
                }
                i += 2;
                continue;
            }
            "++" | "--" => {
                if let Some(n) = postfix_operand_before(toks, lo, i) {
                    f(&n);
                }
                if let Some(n) = direct_operand_after(toks, i + 1, end) {
                    f(&n);
                }
            }
            "&" if is_unary_amp(toks, i) => {
                if let Some(n) = direct_operand_after(toks, i + 1, end) {
                    f(&n);
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn is_unevaluated_keyword(tok: &Token) -> bool {
    matches!(
        &tok.kind,
        TokenKind::Keyword(w)
            if matches!(
                w.as_str(),
                "sizeof" | "_Alignof" | "alignof" | "typeof" | "typeof_unqual"
            )
    )
}

fn skip_unevaluated_operand(toks: &[Token], kw: usize, end: usize) -> Option<usize> {
    let start = kw.checked_add(1)?;
    if start >= end || start >= toks.len() {
        return None;
    }
    if tok_kw(&toks[kw], "sizeof") {
        return skip_unary_operand(toks, start, end);
    }
    if tok_sym(&toks[start], "(") {
        let after = skip_parens(toks, start, end)?;
        if after < end && tok_sym(&toks[after], "{") {
            return Some(skip_balanced(toks, after, end, "{", "}").unwrap_or(after));
        }
        return Some(after);
    }
    None
}

fn skip_unary_operand(toks: &[Token], start: usize, end: usize) -> Option<usize> {
    let mut j = start;
    loop {
        if j >= end {
            return Some(j);
        }
        let tok = &toks[j];
        if is_unevaluated_keyword(tok) {
            if j + 1 < end && tok_sym(&toks[j + 1], "(") {
                j = skip_parens(toks, j + 1, end)?;
                continue;
            }
            if tok_kw(tok, "sizeof") {
                j = skip_unary_operand(toks, j + 1, end)?;
                continue;
            }
            return Some(j);
        }
        let prefix = matches!(
            &tok.kind,
            TokenKind::Symbol(s) if matches!(s.as_str(), "*" | "&" | "+" | "-" | "!" | "~" | "++" | "--")
        );
        if prefix {
            j += 1;
            continue;
        }
        if tok_sym(tok, "(") {
            j = skip_parens(toks, j, end)?;
            if j < end && tok_sym(&toks[j], "{") {
                j = skip_balanced(toks, j, end, "{", "}").unwrap_or(j);
            }
            break;
        }
        break;
    }
    if j < end && starts_primary(&toks[j]) {
        j += 1;
    }
    loop {
        if j >= end {
            break;
        }
        let tok = &toks[j];
        if tok_sym(tok, ".") || tok_sym(tok, "->") {
            if j + 1 < end {
                j += 2;
                continue;
            }
            break;
        }
        if tok_sym(tok, "[") {
            let Some(after) = skip_balanced(toks, j, end, "[", "]") else {
                break;
            };
            j = after;
            continue;
        }
        if tok_sym(tok, "(") {
            let Some(after) = skip_parens(toks, j, end) else {
                break;
            };
            j = after;
            continue;
        }
        if tok_sym(tok, "++") || tok_sym(tok, "--") {
            j += 1;
            continue;
        }
        break;
    }
    Some(j)
}

fn starts_primary(tok: &Token) -> bool {
    matches!(
        tok.kind,
        TokenKind::Ident(_)
            | TokenKind::Keyword(_)
            | TokenKind::IntLit(_)
            | TokenKind::FloatLit(_)
            | TokenKind::CharLit(_)
            | TokenKind::StringLit(_)
            | TokenKind::WideStringLit(_)
    )
}

fn skip_balanced(
    toks: &[Token],
    open: usize,
    end: usize,
    open_sym: &str,
    close_sym: &str,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = open;
    while j < end {
        if tok_sym(&toks[j], open_sym) {
            depth += 1;
        } else if tok_sym(&toks[j], close_sym) {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(j + 1);
            }
        }
        j += 1;
    }
    None
}
