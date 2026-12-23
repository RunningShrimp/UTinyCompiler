//! r18-c79: operand classification for direct-variable-write detection.
//! `direct_lvalue_before` accepts `m`, `(m)` and `((m))` and rejects member,
//! index, dereference and call result targets; prefix/postfix and address-of
//! operand helpers apply the same direct-local restriction.

use super::super::loop_syntax_scan_fn::{skip_parens, tok_sym};
use super::super::*;
use super::token_scan_fn::ident_expr;

fn matching_open_paren(toks: &[Token], lo: usize, close: usize) -> Option<usize> {
    if close >= toks.len() || !tok_sym(&toks[close], ")") {
        return None;
    }
    let mut depth = 0usize;
    let mut j = close;
    loop {
        if j < lo {
            return None;
        }
        if tok_sym(&toks[j], ")") {
            depth += 1;
        } else if tok_sym(&toks[j], "(") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(j);
            }
        }
        if j == 0 {
            return None;
        }
        j -= 1;
    }
}

fn is_postfix_continuation(tok: &Token) -> bool {
    tok_sym(tok, ".") || tok_sym(tok, "->") || tok_sym(tok, "[") || tok_sym(tok, "(")
}

pub(super) fn direct_lvalue_before(toks: &[Token], lo: usize, op_idx: usize) -> Option<String> {
    let j = op_idx.checked_sub(1)?;
    if j < lo || j >= toks.len() {
        return None;
    }
    if let TokenKind::Ident(name) = &toks[j].kind {
        if j > lo {
            let prev = &toks[j - 1];
            if tok_sym(prev, ".") || tok_sym(prev, "->") || tok_sym(prev, "*") || tok_sym(prev, "&")
            {
                return None;
            }
        }
        return Some(name.clone());
    }
    if !tok_sym(&toks[j], ")") {
        return None;
    }
    let open = matching_open_paren(toks, lo, j)?;
    if open > lo {
        let prev = &toks[open - 1];
        if matches!(prev.kind, TokenKind::Ident(_))
            || tok_sym(prev, ")")
            || tok_sym(prev, "]")
            || tok_sym(prev, "*")
            || tok_sym(prev, "&")
            || tok_sym(prev, ".")
            || tok_sym(prev, "->")
        {
            return None;
        }
    }
    ident_expr(toks, open + 1, j)
}

pub(super) fn postfix_operand_before(toks: &[Token], lo: usize, op_idx: usize) -> Option<String> {
    let j = op_idx.checked_sub(1)?;
    if j < lo || j >= toks.len() {
        return None;
    }
    if let TokenKind::Ident(name) = &toks[j].kind {
        if j > lo && (tok_sym(&toks[j - 1], ".") || tok_sym(&toks[j - 1], "->")) {
            return None;
        }
        return Some(name.clone());
    }
    if !tok_sym(&toks[j], ")") {
        return None;
    }
    let open = matching_open_paren(toks, lo, j)?;
    if open > lo && matches!(toks[open - 1].kind, TokenKind::Ident(_)) {
        return None;
    }
    ident_expr(toks, open + 1, j)
}

pub(super) fn direct_operand_after(toks: &[Token], start: usize, end: usize) -> Option<String> {
    if start >= end || start >= toks.len() {
        return None;
    }
    let (name, after) = if let TokenKind::Ident(name) = &toks[start].kind {
        let after = start + 1;
        (name.clone(), after)
    } else if tok_sym(&toks[start], "(") {
        let after = skip_parens(toks, start, end)?;
        let name = ident_expr(toks, start + 1, after - 1)?;
        (name, after)
    } else {
        return None;
    };
    if after < end && is_postfix_continuation(&toks[after]) {
        return None;
    }
    Some(name)
}
