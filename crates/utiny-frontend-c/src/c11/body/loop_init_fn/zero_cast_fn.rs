//! r18-c64 sound zero-constant recognition for the loop guard proof.
//!
//! A zero RHS may be an integer/char literal, a C23 `false`/`nullptr`
//! keyword, or a cast of a zero constant.  A cast is accepted only when its
//! parenthesized prefix is unmistakably a type-name: a builtin/extension type
//! specifier sequence, or a visible typedef that is not shadowed by locals,
//! globals, enumerators, functions or body declarations.  A bare identifier or
//! an arbitrary parenthesized identifier is never a cast, so `(nonzero)(0)`,
//! `(fp)(0)` and `(int)(nonzero)(0)` cannot discharge the proof.

use super::super::loop_syntax_scan_fn::tok_sym;
use super::super::*;
use super::zero_cast_type_fn::{is_cast_type, matching_paren_close};

pub(super) fn is_zero_tokens(
    toks: &[Token],
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> bool {
    let mut s = toks;
    loop {
        if s.len() >= 2
            && tok_sym(&s[0], "(")
            && matching_paren_close(s, 0, s.len()) == Some(s.len() - 1)
        {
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
            _ => false,
        };
    }
    if tok_sym(&s[0], "(")
        && let Some(close) = matching_paren_close(s, 0, s.len())
        && close + 1 < s.len()
        && is_cast_type(&s[1..close], lowerer, declared)
    {
        return is_zero_tokens(&s[close + 1..], lowerer, declared);
    }
    false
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
