//! r18-c61: loop-entry null/zero guard with paired target initialization.
//!
//! For a loop-body read of `name` under a truthy bare local guard `g`, prove
//! that `g` is definitely null/zero at loop entry, that `g`/`name` are not
//! named in the loop condition/post, and that every non-null/non-zero write
//! to `g` in the body is followed on the same straight-line statement path by
//! a plain `name = ...;` assignment.  The scan is deliberately conservative:
//! labels/goto/switch/nested loops and unsupported lvalue writes reject the
//! proof, and conditional control statements between the guard write and the
//! pairing assignment reject it as well.

use super::super::loop_body_scan_fn::looks_decl_start;
use super::super::loop_syntax_scan_fn::{skip_to_semi, tok_sym};
use super::super::*;
use super::LoopCarry;
use super::guard_ctrl_scan_fn::{backward_reentry, has_paren_control};
use super::guard_token_fn::{
    ASSIGN_OPS, ident_after_prefix, is_zero_tokens, lhs_root_before, parse_simple_assign,
};
use super::guard_walk_fn::{Collector, GuardWrite, is_barrier};

pub(super) fn guard_pairing_proof(
    lowerer: &BodyLowerer<'_, '_, '_>,
    carry: &LoopCarry,
    name: &str,
    local: &Local,
    read_start: usize,
    guard: &str,
) -> bool {
    let Some((body_lo, body_hi)) = carry.body_token_range else {
        return false;
    };
    let toks = lowerer.tokens;
    if backward_reentry(toks, body_lo) || has_paren_control(toks, body_lo, body_hi) {
        return false;
    }
    let Some(read_rel) = toks[body_lo..body_hi]
        .iter()
        .position(|t| t.span.start == read_start)
    else {
        return false;
    };
    let read_idx = body_lo + read_rel;
    if !matches!(&toks[read_idx].kind, TokenKind::Ident(n) if n == name) {
        return false;
    }
    if local.declaration.end > carry.body_start_byte
        || local.is_static_or_global
        || carry.control_names.contains(name)
        || carry.control_names.contains(guard)
    {
        return false;
    }
    let escaped = lowerer.escaped_names();
    if escaped.contains_name(name) || lowerer.addressed.contains(name) {
        return false;
    }
    let Some(gloc) = lowerer.find_local(guard) else {
        return false;
    };
    if gloc.is_static_or_global
        || gloc.declaration.end > carry.body_start_byte
        || gloc.init != InitState::Initialized
        || gloc.quals.is_volatile
        || gloc.quals.is_atomic
        || !carry.entry_zero_locals.contains(guard)
        || escaped.contains_name(guard)
        || lowerer.addressed.contains(guard)
    {
        return false;
    }
    let gty = gloc.ty.strip_aligned();
    let tty = local.ty.strip_aligned();
    let scalar = |t: &C11Type| {
        matches!(t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            || t.is_integer()
            || matches!(t, C11Type::Bool)
    };
    if guard == name || !scalar(gty) || !scalar(tty) {
        return false;
    }
    for tok in &toks[body_lo..body_hi] {
        let kw = match &tok.kind {
            TokenKind::Keyword(k) | TokenKind::Ident(k) => k.as_str(),
            _ => continue,
        };
        if matches!(
            kw,
            "goto"
                | "switch"
                | "for"
                | "while"
                | "do"
                | "case"
                | "default"
                | "asm"
                | "__asm"
                | "__asm__"
        ) {
            return false;
        }
    }

    let mut col = Collector::new(toks, guard, name);
    col.walk_seq(body_lo, body_hi, (body_lo.saturating_sub(1), body_hi));
    if col.reject || col.declared.contains(guard) || col.declared.contains(name) {
        return false;
    }
    let guard_ops: BTreeSet<usize> = col.guard_writes.iter().map(|w| w.op_idx).collect();
    let target_ops: BTreeSet<usize> = col.target_assigns.iter().map(|t| t.op_idx).collect();
    if !writes_are_supported(toks, body_lo, body_hi, guard, name, &guard_ops, &target_ops) {
        return false;
    }
    let bound = zero_bound_names(lowerer, &col.declared);
    col.guard_writes
        .iter()
        .all(|w| paired(toks, read_idx, w, name, &bound))
}

/// Names whose bare `NULL`/`nullptr` tokens may denote a non-zero object:
/// visible locals/parameters, declarations in the loop body, globals, and
/// enumerators/constexpr constants.
fn zero_bound_names(
    lowerer: &BodyLowerer<'_, '_, '_>,
    declared: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut bound = BTreeSet::new();
    for scope in &lowerer.scopes {
        for name in scope.keys() {
            bound.insert(name.clone());
        }
    }
    for name in declared {
        bound.insert(name.clone());
    }
    for gv in lowerer.symbols.globals {
        bound.insert(gv.name.clone());
    }
    for name in lowerer.env.enum_consts.keys() {
        bound.insert(name.clone());
    }
    for name in lowerer.env.constexpr_vals.keys() {
        bound.insert(name.clone());
    }
    for name in lowerer.visible.keys() {
        bound.insert((*name).to_owned());
    }
    for name in lowerer.symbols.signatures.keys() {
        bound.insert(name.clone());
    }
    bound
}

fn paired(
    toks: &[Token],
    read_idx: usize,
    w: &GuardWrite,
    target: &str,
    bound: &BTreeSet<String>,
) -> bool {
    if is_zero_tokens(&toks[w.rhs.0..w.rhs.1], bound) {
        return true;
    }
    if !w.direct_block {
        return false;
    }
    let (_, close) = w.block;
    let before_read = w.lhs_idx < read_idx;
    let mut j = w.stmt_end;
    while j < close {
        let tok = &toks[j];
        if tok_sym(tok, ";") {
            j += 1;
            continue;
        }
        if tok_sym(tok, "{") || is_barrier(tok) {
            return false;
        }
        if matches!(&tok.kind, TokenKind::Ident(_))
            && toks.get(j + 1).is_some_and(|t| tok_sym(t, ":"))
        {
            return false;
        }
        if looks_decl_start(toks, j, close) {
            return false;
        }
        let Some(ni) = skip_to_semi(toks, j, close) else {
            return false;
        };
        let Some((_, _, name)) = parse_simple_assign(toks, j, ni) else {
            return false;
        };
        if name == target {
            return !(before_read && ni > read_idx);
        }
        j = ni;
    }
    false
}

fn writes_are_supported(
    toks: &[Token],
    lo: usize,
    hi: usize,
    guard: &str,
    target: &str,
    guard_ops: &BTreeSet<usize>,
    target_ops: &BTreeSet<usize>,
) -> bool {
    for i in lo..hi {
        let TokenKind::Symbol(s) = &toks[i].kind else {
            continue;
        };
        if ASSIGN_OPS.contains(&s.as_str()) {
            if let Some((root, _)) = lhs_root_before(toks, lo, i) {
                if root == guard && (s != "=" || !guard_ops.contains(&i)) {
                    return false;
                }
                if root == target && (s != "=" || !target_ops.contains(&i)) {
                    return false;
                }
            }
        } else if matches!(s.as_str(), "<<" | ">>")
            && toks.get(i + 1).is_some_and(|t| tok_sym(t, "="))
        {
            if let Some((root, _)) = lhs_root_before(toks, lo, i)
                && (root == guard || root == target)
            {
                return false;
            }
        } else if matches!(s.as_str(), "++" | "--") {
            if let Some((root, _)) = lhs_root_before(toks, lo, i)
                && (root == guard || root == target)
            {
                return false;
            }
            if let Some(root) = ident_after_prefix(toks, i + 1, hi)
                && (root == guard || root == target)
            {
                return false;
            }
        } else if s == "&"
            && let Some(root) = ident_after_prefix(toks, i + 1, hi)
            && (root == guard || root == target)
        {
            return false;
        }
    }
    true
}
