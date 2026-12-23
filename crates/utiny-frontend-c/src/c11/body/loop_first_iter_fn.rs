//! r18-c77: first-iteration alias-guarded initialization proof for reads
//! inside nested loops.
//!
//! A simple `for (a = b; cond; post)` initializer makes `a == b` hold at
//! first-loop-body entry when `cond` does not write either side and both are
//! ordinary scalar locals.  When the outer body's first straight-line control
//! statement is a guaranteed-true `if (a == b)` whose then-block unconditionally
//! assigns the read local before any barrier, the first outer iteration
//! initializes it; later iterations keep initialization monotonic.  The proof
//! is analysis-only and token level: `continue`/`break`/`goto`/labels/`asm`
//! and nested blocks before the assignment reject it conservatively.

use super::loop_init_fn::guard_ctrl_scan_fn;
use super::loop_syntax_scan_fn::tok_sym;
use super::*;

mod body_scan_fn;
mod direct_operand_fn;
mod direct_write_fn;
mod token_scan_fn;

use body_scan_fn::{external_entry_into_body, external_entry_into_control, prove_read};

#[derive(Clone)]
pub(super) struct EntryAlias {
    pub(super) left: String,
    pub(super) right: String,
}

/// Captures condition-valid equality aliases from a `for (a = b; ...)`
/// initializer.  Post-expression writes are irrelevant: `post` never runs
/// before the first body iteration.
pub(super) fn entry_aliases(
    lowerer: &BodyLowerer<'_, '_, '_>,
    control: Option<(usize, usize)>,
) -> Vec<EntryAlias> {
    let Some((lo, hi)) = control else {
        return Vec::new();
    };
    let toks = lowerer.tokens;
    let Some((left, right, cond)) = header_alias(toks, lo, hi) else {
        return Vec::new();
    };
    let before_byte = toks.get(lo).map_or(usize::MAX, |t| t.span.start);
    if !alias_side_ok(lowerer, &left, before_byte) || !alias_side_ok(lowerer, &right, before_byte) {
        return Vec::new();
    }
    let (Some(lloc), Some(rloc)) = (lowerer.find_local(&left), lowerer.find_local(&right)) else {
        return Vec::new();
    };
    if lloc.init != InitState::Initialized || rloc.init != InitState::Initialized {
        return Vec::new();
    }
    let lty = lloc.ty.strip_aligned();
    let rty = rloc.ty.strip_aligned();
    if lty != rty || !ValueFact::trackable(lty) {
        return Vec::new();
    }
    let mut watched = BTreeSet::new();
    watched.insert(left.clone());
    watched.insert(right.clone());
    if token_scan_fn::tokens_write_any(toks, cond.start, cond.end, &watched)
        || token_scan_fn::control_or_label_in(toks, cond.start, cond.end)
    {
        return Vec::new();
    }
    vec![EntryAlias { left, right }]
}

/// Extracts `(left, right, condition_range)` from a `for (a = b; cond; ...)`
/// header or from a straight-line `a = b;` immediately preceding a
/// `for`/`while` loop.  A non-empty `for` initializer must itself be the alias.
fn header_alias(toks: &[Token], lo: usize, hi: usize) -> Option<(String, String, Range<usize>)> {
    if let Some((init, cond)) = token_scan_fn::for_header_ranges(toks, lo, hi) {
        if !init.is_empty() {
            let (left, right) = token_scan_fn::parse_init_alias(toks, init)?;
            return Some((left, right, cond));
        }
        let (left, right) = token_scan_fn::preceding_simple_alias(toks, lo)?;
        return Some((left, right, cond));
    }
    if lo >= hi || hi > toks.len() || !tok_sym(&toks[lo], "(") || !tok_sym(&toks[hi - 1], ")") {
        return None;
    }
    let (left, right) = token_scan_fn::preceding_simple_alias(toks, lo)?;
    Some((left, right, (lo + 1)..(hi - 1)))
}

fn alias_side_ok(lowerer: &BodyLowerer<'_, '_, '_>, name: &str, before_byte: usize) -> bool {
    if !lowerer.var_resolves_to_local(name) {
        return false;
    }
    let Some(loc) = lowerer.find_local(name) else {
        return false;
    };
    if loc.is_static_or_global
        || loc.quals.is_volatile
        || loc.quals.is_atomic
        || loc.is_stack_cell
        || loc.ty.is_poisoned()
        || loc.declaration.end > before_byte
        || lowerer.addressed.contains(name)
        || lowerer.escaped_names().contains_name(name)
        || !ValueFact::trackable(&loc.ty)
    {
        return false;
    }
    true
}

/// Proves `name` initialized at `read_start` inside a nested loop when the
/// outermost enclosing loop's first body iteration unconditionally assigns it
/// before reaching the read.
pub(super) fn nested_first_iter_read_ok(
    lowerer: &BodyLowerer<'_, '_, '_>,
    name: &str,
    local: &Local,
    read_start: usize,
) -> bool {
    if lowerer.const_dead > 0 {
        return false;
    }
    let mut real = lowerer.loops.iter().filter(|c| !c.is_switch);
    let Some(outer) = real.next() else {
        return false;
    };
    if real.next().is_none() {
        return false;
    }
    let carry = &outer.carry;
    let Some((body_lo, body_hi)) = carry.body_token_range else {
        return false;
    };
    if local.is_static_or_global
        || local.quals.is_volatile
        || local.quals.is_atomic
        || local.is_stack_cell
        || local.ty.is_poisoned()
        || !ValueFact::trackable(&local.ty)
        || local.declaration.end > carry.body_start_byte
    {
        return false;
    }
    let escaped = lowerer.escaped_names();
    if escaped.contains_name(name) || lowerer.addressed.contains(name) {
        return false;
    }
    let toks = lowerer.tokens;
    let Some(rel) = toks.get(body_lo..body_hi).and_then(|slice| {
        slice.iter().position(|t| {
            t.span.start == read_start && matches!(&t.kind, TokenKind::Ident(n) if n == name)
        })
    }) else {
        return false;
    };
    let read_idx = body_lo + rel;
    if guard_ctrl_scan_fn::backward_reentry(toks, body_lo)
        || external_entry_into_body(toks, body_lo, body_hi)
        || external_entry_into_control(toks, carry.control_token_range)
    {
        return false;
    }
    let aliases: Vec<(String, String)> = carry
        .entry_aliases
        .iter()
        .filter(|al| {
            alias_stable_now(
                lowerer,
                &al.left,
                &al.right,
                carry.body_start_byte,
                &escaped,
            )
        })
        .map(|al| (al.left.clone(), al.right.clone()))
        .collect();
    let mut watched = BTreeSet::new();
    watched.insert(name.to_owned());
    for (left, right) in &aliases {
        watched.insert(left.clone());
        watched.insert(right.clone());
    }
    prove_read(lowerer, carry, read_idx, name, &aliases, &watched)
}

fn alias_stable_now(
    lowerer: &BodyLowerer<'_, '_, '_>,
    left: &str,
    right: &str,
    body_start_byte: usize,
    escaped: &guard_match_fn::GuardEscapes,
) -> bool {
    if left == right {
        return false;
    }
    for name in [left, right] {
        if !lowerer.var_resolves_to_local(name) {
            return false;
        }
        let Some(loc) = lowerer.find_local(name) else {
            return false;
        };
        if loc.is_static_or_global
            || loc.quals.is_volatile
            || loc.quals.is_atomic
            || loc.is_stack_cell
            || loc.ty.is_poisoned()
            || loc.declaration.end > body_start_byte
            || lowerer.addressed.contains(name)
            || escaped.contains_name(name)
            || !ValueFact::trackable(&loc.ty)
        {
            return false;
        }
    }
    let (Some(lloc), Some(rloc)) = (lowerer.find_local(left), lowerer.find_local(right)) else {
        return false;
    };
    lloc.ty.strip_aligned() == rloc.ty.strip_aligned()
}

/// Reports each direct write with its operator token index (r18-c85 scope
/// resolution).
pub(super) fn for_each_direct_write_at(
    toks: &[Token],
    lo: usize,
    hi: usize,
    f: impl FnMut(usize, &str),
) {
    direct_write_fn::for_each_direct_write_at(toks, lo, hi, f);
}

/// Split a parenthesized `for` header into initializer and condition ranges.
pub(super) fn for_header_ranges(
    toks: &[Token],
    lo: usize,
    hi: usize,
) -> Option<(Range<usize>, Range<usize>)> {
    token_scan_fn::for_header_ranges(toks, lo, hi)
}
