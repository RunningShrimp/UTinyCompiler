//! Token-level helpers for the r18-c77 first-iteration alias proof.

use super::super::loop_init_fn::guard_token_fn::{ASSIGN_OPS, ident_after_prefix, lhs_root_before};
use super::super::loop_syntax_scan_fn::{skip_parens, tok_kw, tok_sym};
use super::super::*;

pub(super) fn word(tok: &Token) -> Option<&str> {
    match &tok.kind {
        TokenKind::Keyword(k) | TokenKind::Ident(k) => Some(k.as_str()),
        _ => None,
    }
}

pub(super) fn is_control_word(tok: &Token) -> bool {
    word(tok).is_some_and(|w| {
        matches!(
            w,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "return"
                | "break"
                | "continue"
                | "goto"
                | "asm"
                | "__asm"
                | "__asm__"
                | "asm_inline"
                | "__label__"
        )
    })
}

pub(super) fn is_label_at(toks: &[Token], i: usize) -> bool {
    let TokenKind::Ident(_) = &toks[i].kind else {
        return false;
    };
    if !toks.get(i + 1).is_some_and(|t| tok_sym(t, ":")) {
        return false;
    }
    let prev = i.checked_sub(1).and_then(|j| toks.get(j));
    !prev.is_some_and(|t| {
        tok_sym(t, "?")
            || tok_sym(t, ".")
            || tok_sym(t, "->")
            || word(t).is_some_and(|w| w == "case" || w == "default")
    })
}

pub(super) fn control_or_label_in(toks: &[Token], lo: usize, hi: usize) -> bool {
    let end = hi.min(toks.len());
    for i in lo..end {
        if is_control_word(&toks[i]) {
            return true;
        }
        if i + 1 < end && is_label_at(toks, i) {
            return true;
        }
    }
    false
}

/// Splits the parenthesized `for` header into `init` and `cond` token ranges.
/// Returns `None` for non-`for` headers (no two top-level semicolons) or
/// malformed delimiter balance.
pub(super) fn for_header_ranges(
    toks: &[Token],
    lo: usize,
    hi: usize,
) -> Option<(Range<usize>, Range<usize>)> {
    if lo >= hi || hi > toks.len() {
        return None;
    }
    if !tok_sym(&toks[lo], "(") || !tok_sym(&toks[hi - 1], ")") {
        return None;
    }
    let mut semis = Vec::new();
    let mut depth = 0usize;
    for (i, tok) in toks.iter().enumerate().take(hi - 1).skip(lo + 1) {
        match &tok.kind {
            TokenKind::Symbol(s) if matches!(s.as_str(), "(" | "[" | "{") => depth += 1,
            TokenKind::Symbol(s) if matches!(s.as_str(), ")" | "]" | "}") => {
                depth = depth.checked_sub(1)?;
            }
            TokenKind::Symbol(s) if s == ";" && depth == 0 => semis.push(i),
            _ => {}
        }
    }
    if depth != 0 || semis.len() != 2 {
        return None;
    }
    Some(((lo + 1)..semis[0], (semis[0] + 1)..semis[1]))
}

pub(super) fn parse_init_alias(toks: &[Token], init: Range<usize>) -> Option<(String, String)> {
    if init.len() != 3 || init.end > toks.len() {
        return None;
    }
    let TokenKind::Ident(left) = &toks[init.start].kind else {
        return None;
    };
    if !tok_sym(&toks[init.start + 1], "=") {
        return None;
    }
    let TokenKind::Ident(right) = &toks[init.start + 2].kind else {
        return None;
    };
    if left == right {
        return None;
    }
    Some((left.clone(), right.clone()))
}

/// Matches an immediately preceding `a = b;` statement in the same block
/// right before a `for`/`while` loop header at `header_lo`.
pub(super) fn preceding_simple_alias(toks: &[Token], header_lo: usize) -> Option<(String, String)> {
    let kw = header_lo.checked_sub(1)?;
    if kw >= toks.len() || !(tok_kw(&toks[kw], "for") || tok_kw(&toks[kw], "while")) {
        return None;
    }
    let semi = kw.checked_sub(1)?;
    if !tok_sym(&toks[semi], ";") || kw < 5 {
        return None;
    }
    let start = kw - 4;
    let boundary = &toks[start - 1];
    if !(tok_sym(boundary, ";") || tok_sym(boundary, "{") || tok_sym(boundary, "}")) {
        return None;
    }
    let TokenKind::Ident(left) = &toks[start].kind else {
        return None;
    };
    if !tok_sym(&toks[start + 1], "=") {
        return None;
    }
    let TokenKind::Ident(right) = &toks[start + 2].kind else {
        return None;
    };
    if left == right {
        return None;
    }
    Some((left.clone(), right.clone()))
}

fn strip_outer_parens(toks: &[Token], mut lo: usize, mut hi: usize) -> (usize, usize) {
    while hi > lo + 2 && tok_sym(&toks[lo], "(") {
        let Some(after) = skip_parens(toks, lo, hi) else {
            break;
        };
        if after != hi {
            break;
        }
        lo += 1;
        hi -= 1;
    }
    (lo, hi)
}

fn ident_expr(toks: &[Token], lo: usize, hi: usize) -> Option<String> {
    let (lo, hi) = strip_outer_parens(toks, lo, hi);
    if hi != lo + 1 {
        return None;
    }
    match &toks[lo].kind {
        TokenKind::Ident(name) => Some(name.clone()),
        _ => None,
    }
}

/// Parses only `a == b` / `b == a` (with optional parentheses around sides).
/// Returns `None` for any richer or negated condition so callers reject it.
pub(super) fn parse_alias_eq_condition(
    toks: &[Token],
    lo: usize,
    hi: usize,
) -> Option<(String, String)> {
    if lo >= hi || hi > toks.len() {
        return None;
    }
    let (lo, hi) = strip_outer_parens(toks, lo, hi);
    let mut depth = 0usize;
    for i in lo..hi {
        if tok_sym(&toks[i], "(") {
            depth += 1;
        } else if tok_sym(&toks[i], ")") {
            if depth == 0 {
                return None;
            }
            depth -= 1;
        } else if depth == 0 && tok_sym(&toks[i], "==") {
            let left = ident_expr(toks, lo, i)?;
            let right = ident_expr(toks, i + 1, hi)?;
            if left == right {
                return None;
            }
            return Some((left, right));
        }
    }
    None
}

/// True when the token range writes any watched scalar name (plain/compound
/// assignment, inc/dec, or address-taking).  The lvalue root is matched
/// regardless of parentheses/member/index decoration (`bare` is ignored), so
/// `(m) = x`, `(m)++` and `(m) += 1` count as writes like `guard_invariant`.
pub(super) fn tokens_write_any(
    toks: &[Token],
    lo: usize,
    hi: usize,
    names: &BTreeSet<String>,
) -> bool {
    let end = hi.min(toks.len());
    for i in lo..end {
        let TokenKind::Symbol(s) = &toks[i].kind else {
            continue;
        };
        if ASSIGN_OPS.contains(&s.as_str()) {
            if lhs_root_before(toks, lo, i).is_some_and(|(root, _)| names.contains(&root)) {
                return true;
            }
        } else if matches!(s.as_str(), "<<" | ">>") && i + 1 < end && tok_sym(&toks[i + 1], "=") {
            if lhs_root_before(toks, lo, i).is_some_and(|(root, _)| names.contains(&root)) {
                return true;
            }
        } else if matches!(s.as_str(), "++" | "--") {
            if lhs_root_before(toks, lo, i).is_some_and(|(root, _)| names.contains(&root)) {
                return true;
            }
            if let Some(root) = ident_after_prefix(toks, i + 1, end)
                && names.contains(&root)
            {
                return true;
            }
        } else if s == "&"
            && let Some(root) = ident_after_prefix(toks, i + 1, end)
            && names.contains(&root)
        {
            return true;
        }
    }
    false
}
