//! Token-level statement skipping helpers for the loop-carried analyzer
//! (`r18 card 22`).  These functions never execute or lower code; they only
//! advance over a balanced token range and bail out (`None`) on malformed or
//! unterminated input.

use super::*;

pub(super) fn tok_kw(tok: &Token, name: &str) -> bool {
    matches!(&tok.kind, TokenKind::Keyword(k) if k == name)
}

pub(super) fn tok_sym(tok: &Token, sym: &str) -> bool {
    matches!(&tok.kind, TokenKind::Symbol(s) if s == sym)
}

pub(super) fn skip_parens(toks: &[Token], i: usize, end: usize) -> Option<usize> {
    if !toks
        .get(i)
        .filter(|_| i < end)
        .is_some_and(|t| tok_sym(t, "("))
    {
        return None;
    }
    let mut depth = 0usize;
    let mut j = i;
    while j < end {
        if tok_sym(&toks[j], "(") {
            depth += 1;
        } else if tok_sym(&toks[j], ")") {
            depth -= 1;
            if depth == 0 {
                return Some(j + 1);
            }
        }
        j += 1;
    }
    None
}

pub(super) fn matching_brace(toks: &[Token], open: usize, end: usize) -> Option<usize> {
    if !toks
        .get(open)
        .filter(|_| open < end)
        .is_some_and(|t| tok_sym(t, "{"))
    {
        return None;
    }
    let mut depth = 0usize;
    for (j, tok) in toks.iter().enumerate().take(end).skip(open) {
        if tok_sym(tok, "{") {
            depth += 1;
        } else if tok_sym(tok, "}") {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
    }
    None
}

pub(super) fn skip_to_semi(toks: &[Token], i: usize, end: usize) -> Option<usize> {
    let mut par = 0usize;
    let mut brk = 0usize;
    let mut brc = 0usize;
    let mut j = i;
    while j < end {
        let tok = &toks[j];
        if tok_sym(tok, "(") {
            par += 1;
        } else if tok_sym(tok, ")") {
            par = par.checked_sub(1)?;
        } else if tok_sym(tok, "[") {
            brk += 1;
        } else if tok_sym(tok, "]") {
            brk = brk.checked_sub(1)?;
        } else if tok_sym(tok, "{") {
            brc += 1;
        } else if tok_sym(tok, "}") {
            if brc == 0 {
                return None;
            }
            brc -= 1;
        } else if tok_sym(tok, ";") && par == 0 && brk == 0 && brc == 0 {
            return Some(j + 1);
        }
        j += 1;
    }
    None
}

pub(super) fn skip_stmt(toks: &[Token], mut i: usize, end: usize) -> Option<usize> {
    if i >= end {
        return None;
    }
    let tok = &toks[i];
    if tok_sym(tok, "{") {
        return Some(matching_brace(toks, i, end)? + 1);
    }
    if tok_kw(tok, "if") {
        if !toks.get(i + 1).is_some_and(|t| tok_sym(t, "(")) {
            return None;
        }
        i = skip_parens(toks, i + 1, end)?;
        i = skip_stmt(toks, i, end)?;
        if i < end && tok_kw(&toks[i], "else") {
            i = skip_stmt(toks, i + 1, end)?;
        }
        return Some(i);
    }
    if tok_kw(tok, "while") || tok_kw(tok, "for") || tok_kw(tok, "switch") {
        if !toks.get(i + 1).is_some_and(|t| tok_sym(t, "(")) {
            return None;
        }
        let after_cond = skip_parens(toks, i + 1, end)?;
        return skip_stmt(toks, after_cond, end);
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
        return Some(j + 1);
    }
    if tok_sym(tok, ";") {
        return Some(i + 1);
    }
    if matches!(&tok.kind, TokenKind::Ident(_)) && toks.get(i + 1).is_some_and(|t| tok_sym(t, ":"))
    {
        return skip_stmt(toks, i + 2, end);
    }
    skip_to_semi(toks, i, end)
}
