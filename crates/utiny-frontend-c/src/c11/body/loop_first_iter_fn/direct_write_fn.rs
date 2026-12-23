//! r18-c79: direct-variable-write detection for the first-iteration alias
//! proof.  Only evaluated writes that change the value of a watched local
//! count: parenthesized/direct assignments, inc/dec, and address-taking.
//! Writes through pointer members/indexes/dereferences and calls leave the
//! pointer local's value unchanged, and unevaluated `sizeof`/`_Alignof`/
//! `typeof` operands never execute.

use super::super::guard_match_fn::guard_lvalue_cast_fn::{ends_operand, is_unary_amp};
use super::super::loop_init_fn::guard_token_fn::ASSIGN_OPS;
use super::super::loop_syntax_scan_fn::{skip_parens, tok_sym};
use super::super::*;
use super::direct_operand_fn::{
    direct_lvalue_before, direct_operand_after, postfix_operand_before,
};
use super::token_scan_fn::word;

pub(super) fn tokens_write_direct(
    toks: &[Token],
    lo: usize,
    hi: usize,
    names: &BTreeSet<String>,
) -> bool {
    let end = hi.min(toks.len());
    let mut i = lo;
    while i < end {
        let tok = &toks[i];
        if is_unevaluated_keyword(tok)
            && let Some(after) = skip_unevaluated_operand(toks, i + 1, end)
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
                if direct_lvalue_before(toks, lo, i).is_some_and(|n| names.contains(&n)) {
                    return true;
                }
            }
            "<<" | ">>" if i + 1 < end && tok_sym(&toks[i + 1], "=") => {
                if direct_lvalue_before(toks, lo, i).is_some_and(|n| names.contains(&n)) {
                    return true;
                }
                i += 2;
                continue;
            }
            "++" | "--" => {
                let hit = if i > lo && ends_operand(&toks[i - 1]) {
                    postfix_operand_before(toks, lo, i).is_some_and(|n| names.contains(&n))
                } else {
                    direct_operand_after(toks, i + 1, end).is_some_and(|n| names.contains(&n))
                };
                if hit {
                    return true;
                }
            }
            "&" if is_unary_amp(toks, i)
                && direct_operand_after(toks, i + 1, end).is_some_and(|n| names.contains(&n)) =>
            {
                return true;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn is_unevaluated_keyword(tok: &Token) -> bool {
    word(tok).is_some_and(|w| {
        matches!(
            w,
            "sizeof"
                | "_Alignof"
                | "alignof"
                | "typeof"
                | "typeof_unqual"
                | "__alignof__"
                | "__alignof"
                | "__typeof__"
                | "__typeof"
                | "__typeof_unqual__"
                | "__typeof_unqual"
        )
    })
}

fn skip_unevaluated_operand(toks: &[Token], start: usize, end: usize) -> Option<usize> {
    if start >= end || start >= toks.len() {
        return None;
    }
    if tok_sym(&toks[start], "(") {
        let after = skip_parens(toks, start, end)?;
        if after < end && tok_sym(&toks[after], "{") {
            return Some(skip_balanced(toks, after, end, "{", "}").unwrap_or(after));
        }
        return Some(after);
    }
    if word(&toks[start]) == Some("sizeof") {
        return skip_unary_operand(toks, start, end);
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
            if word(tok) == Some("sizeof") {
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
