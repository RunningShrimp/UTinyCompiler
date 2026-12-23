//! r18 card 22: path-sensitive loop-carried initialization proof.
//!
//! A loop body read of a local that is uninitialized on the first iteration
//! is safe when (1) the read is guarded by a local whose value is known false
//! at loop entry and cannot be changed before the read on the first
//! iteration, and (2) the read local is definitely assigned by a plain `=`
//! before every back-edge of the body.  The token-level analyzer is
//! deliberately conservative: `continue`/`goto`, labels, and unhandled
//! control flow bail out, nested loops/switch are opaque fall-through, and
//! declarations anywhere in the body disqualify same-named candidates.
//! Loop-carried release is only applied to reads whose enclosing real loop is
//! the outermost one (`r18 card 23`); nested loops are rejected because the
//! lexical entry facts captured at lowering can be stale on their first
//! actual execution (zero-trip outer iteration, guard mutated in outer body).

use super::loop_body_scan_fn::scan_loop_body;
use super::loop_first_iter_fn::{self, EntryAlias};
use super::loop_syntax_scan_fn::{matching_brace, skip_parens, skip_stmt, tok_kw, tok_sym};
use super::*;

pub(super) mod guard_ctrl_scan_fn;
mod guard_invariant;
pub(super) mod guard_token_fn;
mod guard_walk_fn;
mod zero_cast_fn;
mod zero_cast_type_fn;

/// r18 card 22: token-level summary of a braced loop body used to prove
/// loop-carried initialization on every back-edge path.
#[derive(Clone, Default)]
pub(super) struct LoopBodySummary {
    pub(super) falls_through: bool,
    pub(super) must_assigned: BTreeSet<String>,
    pub(super) declared: BTreeSet<String>,
}

/// r18 card 22: loop-entry facts captured before lowering the body.
#[derive(Clone, Default)]
pub(super) struct LoopCarry {
    pub(super) body_token_range: Option<(usize, usize)>,
    pub(super) control_token_range: Option<(usize, usize)>,
    /// Braced or single-statement loop body token range, used to reject stale
    /// predicate guards/facts whose locals the loop body can modify.
    pub(super) scan_range: Option<(usize, usize)>,
    pub(super) body_start_byte: usize,
    pub(super) entry_zero_flags: BTreeSet<String>,
    pub(super) entry_zero_locals: BTreeSet<String>,
    pub(super) control_names: BTreeSet<String>,
    pub(super) summary: Option<LoopBodySummary>,
    pub(super) entry_aliases: Vec<EntryAlias>,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Captures loop-entry flag/local zero facts, the control-expression
    /// names, and the braced body summary before lowering the body.
    pub(super) fn loop_carry(&self, control: Option<(usize, usize)>) -> LoopCarry {
        let entry_zero_flags = self
            .flag_implies
            .iter()
            .filter(|(_, st)| matches!(st, FlagState::Zero))
            .map(|(name, _)| name.clone())
            .collect();
        let mut entry_zero_locals = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for scope in self.scopes.iter().rev() {
            for (name, loc) in scope {
                if !seen.insert(name.clone()) {
                    continue;
                }
                if loc.is_static_or_global
                    || loc.init != InitState::Initialized
                    || loc.quals.is_volatile
                    || loc.quals.is_atomic
                {
                    continue;
                }
                let ty = loc.ty.strip_aligned();
                let zero = if matches!(ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
                    loc.definitely_null || loc.value_fact == ValueFact::Zero
                } else if ty.is_integer() || matches!(ty, C11Type::Bool) {
                    loc.value_fact == ValueFact::Zero
                } else {
                    false
                };
                if zero {
                    entry_zero_locals.insert(name.clone());
                }
            }
        }
        let mut control_names = BTreeSet::new();
        if let Some((lo, hi)) = control
            && let Some(toks) = self.tokens.get(lo..hi)
        {
            for tok in toks {
                if let TokenKind::Ident(name) = &tok.kind {
                    control_names.insert(name.clone());
                }
            }
        }
        let entry_aliases = loop_first_iter_fn::entry_aliases(self, control);
        let scan_range = match self.tokens.get(self.index) {
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "{" => matching_brace(self.tokens, self.index, self.tokens.len())
                .map(|close| (self.index + 1, close)),
            _ => skip_stmt(self.tokens, self.index, self.tokens.len()).map(|end| (self.index, end)),
        };
        let mut carry = LoopCarry {
            entry_zero_flags,
            entry_zero_locals,
            control_names,
            entry_aliases,
            control_token_range: control,
            scan_range,
            ..LoopCarry::default()
        };
        if let Some(Token {
            kind: TokenKind::Symbol(sym),
            span,
        }) = self.tokens.get(self.index)
            && sym == "{"
            && let Some(close) = matching_brace(self.tokens, self.index, self.tokens.len())
        {
            let start = self.index + 1;
            carry.body_token_range = Some((start, close));
            carry.body_start_byte = span.start;
            carry.summary = scan_loop_body(&self.tokens[start..close], self.env);
        }
        carry
    }

    /// r18-c61: token range of the condition in `do { ... } while (cond);`.
    pub(super) fn do_while_control_range(&self) -> Option<(usize, usize)> {
        if !self.tokens.get(self.index).is_some_and(|t| tok_sym(t, "{")) {
            return None;
        }
        let close = matching_brace(self.tokens, self.index, self.tokens.len())?;
        let mut j = close + 1;
        if !self.tokens.get(j).is_some_and(|t| tok_kw(t, "while")) {
            return None;
        }
        j += 1;
        let after = skip_parens(self.tokens, j, self.tokens.len())?;
        Some((j, after))
    }

    /// r18 card 24: lowers a loop condition or `for` post expression with the
    /// carried-release barrier raised, so a nested loop's control expression
    /// cannot borrow the enclosing loop's body proof.
    pub(super) fn lower_loop_control<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> C11Result<T>,
    ) -> C11Result<T> {
        self.loop_control_depth += 1;
        let res = f(self);
        self.loop_control_depth -= 1;
        res
    }

    /// True when `name` (`local`) is read uninitialized inside a loop body
    /// but is proven initialized on every previous iteration carrying this
    /// path, under a guard that is false at loop entry.
    pub(super) fn loop_carried_read_ok(
        &self,
        name: &str,
        local: &Local,
        read_start: usize,
    ) -> bool {
        // r18 card 24: loop condition/post expressions are re-evaluated
        // inside the enclosing iteration before its back-edge assignment, so
        // an enclosing loop's lexical entry facts and body scan are stale.
        if self.loop_control_depth > 0 {
            return false;
        }
        // Only the outermost real loop may use loop-carried release.  A
        // nested loop's first actual execution may happen after an enclosing
        // iteration skipped it (zero-trip inner loop) or changed the guard,
        // so lexically captured entry facts are not valid there.
        let mut real_loops = self.loops.iter().filter(|c| !c.is_switch);
        let Some(ctx) = real_loops.next_back() else {
            return false;
        };
        if real_loops.next().is_some() {
            return loop_first_iter_fn::nested_first_iter_read_ok(self, name, local, read_start);
        }
        let carry = &ctx.carry;
        let Some((body_lo, body_hi)) = carry.body_token_range else {
            return false;
        };
        // r18-c62: a function-level goto back to a label before the loop can
        // re-enter it with non-zero lexical entry facts, invalidating both the
        // pairing proof and the body-summary fallback below.
        // r18-c63: parenthesized statement-expression control flow can bypass
        // the summary fallback too, so reject it before both proof paths.
        if guard_ctrl_scan_fn::backward_reentry(self.tokens, body_lo)
            || guard_ctrl_scan_fn::has_paren_control(self.tokens, body_lo, body_hi)
        {
            return false;
        }
        if local.declaration.end > carry.body_start_byte || local.is_static_or_global {
            return false;
        }
        if let Some(summary) = &carry.summary
            && summary.declared.contains(name)
        {
            return false;
        }
        // r18-c61: entry-zero guard with a paired target assignment on every
        // straight-line path that makes the guard non-null/non-zero.
        for g in self.truthy_locals.iter().rev() {
            if g != name
                && guard_invariant::guard_pairing_proof(self, carry, name, local, read_start, g)
            {
                return true;
            }
        }
        let Some(summary) = &carry.summary else {
            return false;
        };
        if summary.falls_through && !summary.must_assigned.contains(name) {
            return false;
        }
        let escaped = self.escaped_names();
        for g in self.truthy_locals.iter().rev() {
            if g == name
                || !carry.entry_zero_flags.contains(g)
                || summary.declared.contains(g)
                || escaped.contains_name(g)
                || self.addressed.contains(g)
            {
                continue;
            }
            let Some(gloc) = self.find_local(g) else {
                continue;
            };
            if gloc.declaration.end > carry.body_start_byte || gloc.init != InitState::Initialized {
                continue;
            }
            if !guard_written_before(self.tokens, body_lo, body_hi, read_start, g) {
                return true;
            }
        }
        false
    }
}

/// True when `guard` has an assignment or inc/dec before the read token
/// inside the loop body.
fn guard_written_before(
    tokens: &[Token],
    body_lo: usize,
    body_hi: usize,
    read_start: usize,
    guard: &str,
) -> bool {
    let Some(rel) = tokens[body_lo..body_hi]
        .iter()
        .position(|t| t.span.start == read_start)
    else {
        return true;
    };
    let read_idx = body_lo + rel;
    for i in body_lo..read_idx {
        if !matches!(&tokens[i].kind, TokenKind::Ident(n) if n == guard) {
            continue;
        }
        if i > body_lo && (tok_sym(&tokens[i - 1], "++") || tok_sym(&tokens[i - 1], "--")) {
            return true;
        }
        if write_after(tokens, i + 1, read_idx) {
            return true;
        }
    }
    false
}

fn write_after(tokens: &[Token], mut j: usize, limit: usize) -> bool {
    while j < limit && tok_sym(&tokens[j], ")") {
        j += 1;
    }
    let Some(tok) = tokens.get(j).filter(|_| j < limit) else {
        return false;
    };
    let TokenKind::Symbol(s) = &tok.kind else {
        return false;
    };
    if matches!(
        s.as_str(),
        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<<=" | ">>=" | "&=" | "^=" | "|=" | "++" | "--"
    ) {
        return true;
    }
    matches!(s.as_str(), "<<" | ">>") && j + 1 < limit && tok_sym(&tokens[j + 1], "=")
}
