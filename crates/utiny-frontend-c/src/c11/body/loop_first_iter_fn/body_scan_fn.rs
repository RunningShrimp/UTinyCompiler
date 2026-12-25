//! r18-c77 outer-body first-iteration scan.

use super::super::loop_body_scan_fn::{collect_decl_names, looks_decl_start};
use super::super::loop_init_fn::LoopCarry;
use super::super::loop_init_fn::guard_token_fn::parse_simple_assign;
use super::super::loop_syntax_scan_fn::{
    matching_brace, skip_parens, skip_stmt, skip_to_semi, tok_kw, tok_sym,
};
use super::super::*;
use super::token_scan_fn;

/// Rejects a function-level `goto` outside the loop body that names a label
/// defined inside the body.  Internal macros such as `scoped_guard()` may
/// define and target their own labels inside a nested loop and stay allowed.
pub(super) fn external_entry_into_body(toks: &[Token], body_lo: usize, body_hi: usize) -> bool {
    let mut labels = BTreeSet::new();
    for i in body_lo..body_hi.min(toks.len()) {
        if token_scan_fn::is_label_at(toks, i)
            && let TokenKind::Ident(name) = &toks[i].kind
        {
            labels.insert(name.clone());
        }
    }
    if labels.is_empty() {
        return false;
    }
    for (i, tok) in toks.iter().enumerate() {
        if token_scan_fn::word(tok) != Some("goto") {
            continue;
        }
        let next = toks.get(i + 1);
        if next.is_some_and(|t| tok_sym(t, "*")) {
            return true;
        }
        if let Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) = next
            && labels.contains(name)
            && (i < body_lo || i >= body_hi)
        {
            return true;
        }
    }
    false
}

/// Rejects a `goto` outside the loop control tokens that names a label defined
/// inside them, such as a statement-expression label in a `for` post or
/// condition.  Gotos contained inside the control range stay allowed; labels
/// and gotos inside the loop body are handled by `external_entry_into_body`.
pub(super) fn external_entry_into_control(toks: &[Token], control: Option<(usize, usize)>) -> bool {
    let Some((lo, hi)) = control else {
        return false;
    };
    let hi = hi.min(toks.len());
    if lo >= hi {
        return false;
    }
    let mut labels = BTreeSet::new();
    for i in lo..hi {
        if token_scan_fn::is_label_at(toks, i)
            && let TokenKind::Ident(name) = &toks[i].kind
        {
            labels.insert(name.clone());
        }
    }
    if labels.is_empty() {
        return false;
    }
    for (i, tok) in toks.iter().enumerate() {
        if token_scan_fn::word(tok) != Some("goto") {
            continue;
        }
        let next = toks.get(i + 1);
        if next.is_some_and(|t| tok_sym(t, "*")) {
            return true;
        }
        if let Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) = next
            && labels.contains(name)
            && !(i >= lo && i < hi)
        {
            return true;
        }
    }
    false
}

pub(super) fn prove_read(
    lowerer: &BodyLowerer<'_, '_, '_>,
    carry: &LoopCarry,
    read_idx: usize,
    target: &str,
    aliases: &[(String, String)],
    watched: &BTreeSet<String>,
) -> bool {
    let toks = lowerer.tokens;
    let Some((body_lo, body_hi)) = carry.body_token_range else {
        return false;
    };
    let mut i = body_lo;
    while i < body_hi {
        let Some(tok) = toks.get(i) else {
            return false;
        };
        if tok_sym(tok, ";") {
            if read_idx == i {
                return false;
            }
            i += 1;
            continue;
        }
        if tok_kw(tok, "if") {
            return prove_guarded_if(lowerer, i, read_idx, target, aliases, watched);
        }
        if tok_sym(tok, "{")
            || token_scan_fn::is_control_word(tok)
            || token_scan_fn::is_label_at(toks, i)
        {
            return false;
        }
        let Some(ni) = skip_to_semi(toks, i, body_hi) else {
            return false;
        };
        if read_idx < ni {
            return false;
        }
        if token_scan_fn::control_or_label_in(toks, i, ni) {
            return false;
        }
        if looks_decl_start(toks, i, ni, lowerer.env) {
            let mut declared = BTreeSet::new();
            collect_decl_names(toks, i, ni, &mut declared);
            if declared.iter().any(|name| watched.contains(name)) {
                return false;
            }
        } else if let Some((_, _, assigned)) = parse_simple_assign(toks, i, ni) {
            if assigned == target {
                return true;
            }
        }
        if token_scan_fn::tokens_write_any(toks, i, ni, watched) {
            return false;
        }
        i = ni;
    }
    false
}

fn prove_guarded_if(
    lowerer: &BodyLowerer<'_, '_, '_>,
    if_idx: usize,
    read_idx: usize,
    target: &str,
    aliases: &[(String, String)],
    watched: &BTreeSet<String>,
) -> bool {
    let toks = lowerer.tokens;
    let Some((_, body_hi)) = lowerer
        .loops
        .iter()
        .find(|c| !c.is_switch)
        .and_then(|c| c.carry.body_token_range)
    else {
        return false;
    };
    if !toks.get(if_idx + 1).is_some_and(|t| tok_sym(t, "(")) {
        return false;
    }
    let Some(after_cond) = skip_parens(toks, if_idx + 1, body_hi) else {
        return false;
    };
    let cond_hi = after_cond.saturating_sub(1);
    let Some((left, right)) = token_scan_fn::parse_alias_eq_condition(toks, if_idx + 2, cond_hi)
    else {
        return false;
    };
    let matched = aliases
        .iter()
        .any(|(a, b)| (*a == left && *b == right) || (*a == right && *b == left));
    if !matched {
        return false;
    }
    if !toks.get(after_cond).is_some_and(|t| tok_sym(t, "{")) {
        return false;
    }
    let Some(then_close) = matching_brace(toks, after_cond, body_hi) else {
        return false;
    };
    let Some(assign_end) =
        straight_line_target_assign(lowerer, after_cond + 1, then_close, target, watched)
    else {
        return false;
    };
    let mut after_if = then_close + 1;
    let mut else_range = None;
    if toks.get(after_if).is_some_and(|t| tok_kw(t, "else")) {
        let else_start = after_if + 1;
        let Some(else_end) = skip_stmt(toks, else_start, body_hi) else {
            return false;
        };
        else_range = Some((else_start, else_end));
        after_if = else_end;
    }
    if read_idx < after_cond {
        return false;
    }
    if read_idx > after_cond && read_idx < then_close {
        return read_idx >= assign_end;
    }
    if let Some((else_lo, else_hi)) = else_range
        && read_idx >= else_lo
        && read_idx < else_hi
    {
        return false;
    }
    read_idx >= after_if
}

fn straight_line_target_assign(
    lowerer: &BodyLowerer<'_, '_, '_>,
    lo: usize,
    hi: usize,
    target: &str,
    watched: &BTreeSet<String>,
) -> Option<usize> {
    let toks = lowerer.tokens;
    let mut i = lo;
    while i < hi {
        let tok = toks.get(i)?;
        if tok_sym(tok, ";") {
            i += 1;
            continue;
        }
        if tok_sym(tok, "{")
            || token_scan_fn::is_control_word(tok)
            || token_scan_fn::is_label_at(toks, i)
        {
            return None;
        }
        let ni = skip_to_semi(toks, i, hi)?;
        if token_scan_fn::control_or_label_in(toks, i, ni) {
            return None;
        }
        if looks_decl_start(toks, i, ni, lowerer.env) {
            let mut declared = BTreeSet::new();
            collect_decl_names(toks, i, ni, &mut declared);
            if declared.iter().any(|name| watched.contains(name)) {
                return None;
            }
            i = ni;
            continue;
        }
        if let Some((_, _, assigned)) = parse_simple_assign(toks, i, ni) {
            if assigned == target {
                return Some(ni);
            }
            if watched.contains(&assigned) {
                return None;
            }
        }
        if token_scan_fn::tokens_write_any(toks, i, ni, watched) {
            return None;
        }
        i = ni;
    }
    None
}
