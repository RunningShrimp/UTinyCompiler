//! Operand-range and root-identifier collection for unresolved writes and
//! address-of expressions. Type names inside casts and member names after
//! `.`/`->` are skipped; all other expression roots are returned as paths.

use super::super::guard_scan_fn::{ident, matching_paren, sym};
use super::super::*;
use super::guard_lvalue_fn::{is_decl_kw, is_qual_kw};

fn type_like(tokens: &[Token], lo: usize, hi: usize) -> bool {
    hi > lo
        && tokens.get(lo..hi).is_some_and(|ts| {
            let mut idents = 0usize;
            ts.iter().all(|t| match &t.kind {
                TokenKind::Ident(_) => {
                    idents += 1;
                    idents <= 1
                }
                TokenKind::Keyword(kw) => is_decl_kw(kw) || is_qual_kw(kw),
                TokenKind::Symbol(s) => s == "*",
                _ => false,
            })
        })
}

fn starts_cast_operand(tokens: &[Token], after: usize) -> bool {
    match tokens.get(after).map(|t| &t.kind) {
        Some(
            TokenKind::Ident(_)
            | TokenKind::IntLit(_)
            | TokenKind::FloatLit(_)
            | TokenKind::CharLit(_)
            | TokenKind::StringLit(_)
            | TokenKind::WideStringLit(_),
        ) => true,
        Some(TokenKind::Symbol(s)) => matches!(s.as_str(), "(" | "*" | "&" | "!" | "~"),
        _ => false,
    }
}

fn is_cast_type_ident(tokens: &[Token], i: usize, end: usize) -> bool {
    if i == 0 || !sym(tokens.get(i - 1), "(") {
        return false;
    }
    let Some(close) = matching_paren(tokens, i - 1) else {
        return false;
    };
    close < end && type_like(tokens, i, close) && starts_cast_operand(tokens, close + 1)
}

pub(super) fn collect_roots(
    tokens: &[Token],
    start: usize,
    end: usize,
    out: &mut BTreeSet<String>,
) {
    for i in start..end.min(tokens.len()) {
        let Some(name) = ident(tokens.get(i)) else {
            continue;
        };
        if i > 0 {
            match &tokens[i - 1].kind {
                TokenKind::Symbol(s) if s == "." || s == "->" => continue,
                TokenKind::Keyword(kw) if matches!(kw.as_str(), "struct" | "union" | "enum") => {
                    continue;
                }
                _ => {}
            }
        }
        if sym(tokens.get(i + 1), "(") || is_cast_type_ident(tokens, i, end) {
            continue;
        }
        out.insert(name.to_owned());
    }
}

pub(super) fn forward_operand_end(tokens: &[Token], start: usize) -> usize {
    let (mut paren, mut bracket) = (0usize, 0usize);
    let mut top_open = start;
    let mut was_expect = true;
    let mut expect = true;
    let mut j = start;
    while j < tokens.len() {
        let tok = &tokens[j];
        if paren > 0 || bracket > 0 {
            match &tok.kind {
                TokenKind::Symbol(s) if s == "(" => paren += 1,
                TokenKind::Symbol(s) if s == ")" => {
                    if paren == 0 {
                        break;
                    }
                    paren -= 1;
                    if paren == 0 && bracket == 0 {
                        expect = was_expect
                            && type_like(tokens, top_open + 1, j)
                            && starts_cast_operand(tokens, j + 1);
                    }
                }
                TokenKind::Symbol(s) if s == "[" => bracket += 1,
                TokenKind::Symbol(s) if s == "]" => {
                    if bracket == 0 {
                        break;
                    }
                    bracket -= 1;
                    if paren == 0 && bracket == 0 {
                        expect = false;
                    }
                }
                _ => {}
            }
            j += 1;
            continue;
        }
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => {
                top_open = j;
                was_expect = expect;
                paren = 1;
                j += 1;
            }
            TokenKind::Symbol(s) if s == "[" => {
                bracket = 1;
                j += 1;
            }
            TokenKind::Symbol(s) if s == "." || s == "->" => {
                if expect {
                    break;
                }
                if matches!(
                    tokens.get(j + 1).map(|t| &t.kind),
                    Some(TokenKind::Ident(_))
                ) {
                    j += 2;
                } else {
                    break;
                }
            }
            TokenKind::Symbol(s) if s == "++" || s == "--" => j += 1,
            TokenKind::Symbol(s) if matches!(s.as_str(), "*" | "&" | "+" | "-" | "!" | "~") => {
                if !expect {
                    break;
                }
                j += 1;
            }
            TokenKind::Ident(_)
            | TokenKind::IntLit(_)
            | TokenKind::FloatLit(_)
            | TokenKind::CharLit(_)
            | TokenKind::StringLit(_)
            | TokenKind::WideStringLit(_) => {
                if !expect {
                    break;
                }
                expect = false;
                j += 1;
            }
            TokenKind::Keyword(kw)
                if matches!(
                    kw.as_str(),
                    "sizeof" | "_Alignof" | "typeof" | "typeof_unqual"
                ) =>
            {
                if !expect {
                    break;
                }
                expect = false;
                j += 1;
            }
            _ => break,
        }
    }
    j
}

pub(in crate::c11::body) fn ends_operand(tok: &Token) -> bool {
    match &tok.kind {
        TokenKind::Ident(_)
        | TokenKind::IntLit(_)
        | TokenKind::FloatLit(_)
        | TokenKind::CharLit(_)
        | TokenKind::StringLit(_)
        | TokenKind::WideStringLit(_) => true,
        TokenKind::Symbol(s) => matches!(s.as_str(), ")" | "]" | "++" | "--"),
        _ => false,
    }
}

fn matching_open_paren(tokens: &[Token], close: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = close;
    loop {
        match tokens.get(j).map(|t| &t.kind) {
            Some(TokenKind::Symbol(s)) if s == ")" => depth += 1,
            Some(TokenKind::Symbol(s)) if s == "(" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j);
                }
            }
            Some(_) => {}
            None => return None,
        }
        if j == 0 {
            return None;
        }
        j -= 1;
    }
}

pub(in crate::c11::body) fn is_unary_amp(tokens: &[Token], i: usize) -> bool {
    if i == 0 || !ends_operand(&tokens[i - 1]) {
        return true;
    }
    if !sym(tokens.get(i - 1), ")") {
        return false;
    }
    let Some(open) = matching_open_paren(tokens, i - 1) else {
        return false;
    };
    let definite_type = (open + 1..i - 1).any(|k| match &tokens[k].kind {
        TokenKind::Keyword(kw) => is_decl_kw(kw) || is_qual_kw(kw),
        TokenKind::Symbol(s) => s == "*",
        _ => false,
    });
    definite_type && type_like(tokens, open + 1, i - 1)
}
