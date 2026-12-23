//! r18-c61 token-level helpers for the loop guard pairing proof: plain
//! assignment shape and lvalue root lookup.  Zero-constant recognition lives
//! in `zero_cast_fn.rs` (r18-c64) where the type environment is available.

use super::super::loop_syntax_scan_fn::tok_sym;
use super::super::*;

pub(in crate::c11::body) const ASSIGN_OPS: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|=",
];

/// Matches a standalone `name = expr ;` statement and returns
/// `(lhs_idx, op_idx, name)`.
pub(in crate::c11::body) fn parse_simple_assign(
    toks: &[Token],
    start: usize,
    ni: usize,
) -> Option<(usize, usize, String)> {
    if ni <= start + 3 || ni > toks.len() {
        return None;
    }
    let TokenKind::Ident(name) = &toks[start].kind else {
        return None;
    };
    if !tok_sym(&toks[start + 1], "=") || !tok_sym(&toks[ni - 1], ";") {
        return None;
    }
    Some((start, start + 1, name.clone()))
}

/// Identifies the root local written before an assignment/incdec operator.
/// Returns `(name, bare)` where `bare` is false for member/index/parenthesized
/// lvalues (conservatively rejected when they touch the guard or target).
pub(in crate::c11::body) fn lhs_root_before(
    toks: &[Token],
    lo: usize,
    op_idx: usize,
) -> Option<(String, bool)> {
    let mut j = op_idx.checked_sub(1)?;
    let mut bare = true;
    for _ in 0..32 {
        if j < lo {
            return None;
        }
        let tok = &toks[j];
        if tok_sym(tok, "]") {
            let open = matching_delim_back(toks, lo, j, "[", "]")?;
            if open == 0 {
                return None;
            }
            j = open - 1;
            bare = false;
            continue;
        }
        if let TokenKind::Ident(name) = &tok.kind {
            if j > lo && (tok_sym(&toks[j - 1], ".") || tok_sym(&toks[j - 1], "->")) {
                if j < lo + 2 {
                    return None;
                }
                j -= 2;
                bare = false;
                continue;
            }
            if j > lo && (tok_sym(&toks[j - 1], "*") || tok_sym(&toks[j - 1], "&")) {
                return None;
            }
            return Some((name.clone(), bare));
        }
        if tok_sym(tok, ")") {
            let open = matching_delim_back(toks, lo, j, "(", ")")?;
            let mut a = open + 1;
            let mut b = j;
            loop {
                if a + 1 == b {
                    if let TokenKind::Ident(name) = &toks[a].kind {
                        return Some((name.clone(), false));
                    }
                    return None;
                }
                if tok_sym(&toks[a], "(")
                    && let Some(close) = matching_paren_close(toks, a)
                    && close == b - 1
                {
                    a += 1;
                    b -= 1;
                    continue;
                }
                return None;
            }
        }
        return None;
    }
    None
}

/// First identifier after an operator, skipping any opening parentheses.
pub(in crate::c11::body) fn ident_after_prefix(
    toks: &[Token],
    mut j: usize,
    end: usize,
) -> Option<String> {
    while j < end && tok_sym(&toks[j], "(") {
        j += 1;
    }
    if j < end
        && let TokenKind::Ident(name) = &toks[j].kind
    {
        return Some(name.clone());
    }
    None
}

fn matching_delim_back(
    toks: &[Token],
    lo: usize,
    close: usize,
    open_sym: &str,
    close_sym: &str,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = close;
    loop {
        if j < lo {
            return None;
        }
        if tok_sym(&toks[j], close_sym) {
            depth += 1;
        } else if tok_sym(&toks[j], open_sym) {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
        if j == lo {
            return None;
        }
        j -= 1;
    }
}

fn matching_paren_close(toks: &[Token], open: usize) -> Option<usize> {
    if !tok_sym(toks.get(open)?, "(") {
        return None;
    }
    let mut depth = 0usize;
    for (j, tok) in toks.iter().enumerate().skip(open) {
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
