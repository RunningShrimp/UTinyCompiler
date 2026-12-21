//! r18-c61 token-level helpers for the loop guard pairing proof: plain
//! assignment shape, null/zero constant recognition, and lvalue root lookup.

use super::super::loop_syntax_scan_fn::tok_sym;
use super::super::*;

pub(super) const ASSIGN_OPS: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|=",
];

/// Matches a standalone `name = expr ;` statement and returns
/// `(lhs_idx, op_idx, name)`.
pub(super) fn parse_simple_assign(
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

/// True when the RHS tokens are a null/zero constant after preprocessing,
/// including `0`, `false`, unshadowed `NULL`/`nullptr`, `(void *)0`, casts
/// and redundant parentheses.  A bare `NULL`/`nullptr` identifier bound as
/// a local, parameter, global, enumerator or constexpr is not a zero constant.
pub(super) fn is_zero_tokens(toks: &[Token], bound: &BTreeSet<String>) -> bool {
    let mut s = toks;
    loop {
        if s.len() >= 2 && tok_sym(&s[0], "(") && matching_paren_close(s, 0) == Some(s.len() - 1) {
            s = &s[1..s.len() - 1];
            continue;
        }
        break;
    }
    if s.is_empty() {
        return false;
    }
    if s.len() == 1 {
        return match &s[0].kind {
            TokenKind::IntLit(lit) => lit_is_zero(lit),
            TokenKind::CharLit(v) => *v == 0,
            TokenKind::Keyword(k) => k == "false" || k == "nullptr",
            TokenKind::Ident(name) => {
                (name == "NULL" || name == "nullptr") && !bound.contains(name)
            }
            _ => false,
        };
    }
    if tok_sym(&s[0], "(")
        && let Some(close) = matching_paren_close(s, 0)
        && close + 1 < s.len()
        && looks_like_type_tokens(&s[1..close])
    {
        return is_zero_tokens(&s[close + 1..], bound);
    }
    false
}

/// Identifies the root local written before an assignment/incdec operator.
/// Returns `(name, bare)` where `bare` is false for member/index/parenthesized
/// lvalues (conservatively rejected when they touch the guard or target).
pub(super) fn lhs_root_before(toks: &[Token], lo: usize, op_idx: usize) -> Option<(String, bool)> {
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
pub(super) fn ident_after_prefix(toks: &[Token], mut j: usize, end: usize) -> Option<String> {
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

fn looks_like_type_tokens(toks: &[Token]) -> bool {
    if toks.is_empty() {
        return false;
    }
    toks.iter().all(|tok| match &tok.kind {
        TokenKind::Keyword(k) => matches!(
            k.as_str(),
            "void"
                | "char"
                | "short"
                | "int"
                | "long"
                | "float"
                | "double"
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
                | "__int128"
                | "_Atomic"
                | "typeof"
                | "__typeof__"
                | "__typeof"
        ),
        TokenKind::Symbol(s) => matches!(s.as_str(), "*" | "(" | ")"),
        TokenKind::Ident(_) => true,
        _ => false,
    })
}

fn lit_is_zero(lit: &str) -> bool {
    let t: String = lit
        .chars()
        .filter(|c| !matches!(c, 'u' | 'U' | 'l' | 'L' | '\''))
        .collect();
    let (radix, digits) = if let Some(d) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (16, d)
    } else if let Some(d) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        (2, d)
    } else if t.len() > 1 && t.starts_with('0') {
        (8, &t[1..])
    } else {
        (10, t.as_str())
    };
    digits.is_empty() || u128::from_str_radix(digits, radix).is_ok_and(|value| value == 0)
}
