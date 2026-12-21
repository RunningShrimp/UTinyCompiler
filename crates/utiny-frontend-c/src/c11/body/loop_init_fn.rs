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
use super::loop_syntax_scan_fn::{matching_brace, tok_sym};
use super::*;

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
    pub(super) body_start_byte: usize,
    pub(super) entry_zero_flags: BTreeSet<String>,
    pub(super) summary: Option<LoopBodySummary>,
}

/// Picks a local whose definitely-null state explains every non-initialized
/// path of `var`: if the guard is truthy, those paths are impossible.
pub(super) fn guard_name(
    paths: &[BTreeMap<String, (InitState, bool)>],
    names: &[String],
    var: &str,
) -> Option<String> {
    for cand in names {
        if cand == var {
            continue;
        }
        let mut any_uninit = false;
        let mut guarded = true;
        for p in paths {
            if let Some(&(st, _)) = p.get(var)
                && st != InitState::Initialized
            {
                any_uninit = true;
                if !p.get(cand).is_some_and(|&(_, dnull)| dnull) {
                    guarded = false;
                    break;
                }
            }
        }
        if any_uninit && guarded {
            return Some(cand.clone());
        }
    }
    None
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Captures loop-entry flag facts and the braced body summary before
    /// lowering the body.
    pub(super) fn loop_carry(&self) -> LoopCarry {
        let entry_zero_flags = self
            .flag_implies
            .iter()
            .filter(|(_, st)| matches!(st, FlagState::Zero))
            .map(|(name, _)| name.clone())
            .collect();
        let mut carry = LoopCarry {
            entry_zero_flags,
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
            carry.summary = scan_loop_body(&self.tokens[start..close]);
        }
        carry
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
    /// path, under a guard that is false at loop entry and unwritten before
    /// the read.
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
        // so lexically captured `entry_zero_flags` are not valid there.
        // Selecting the innermost real loop unconditionally also prevents a
        // summary-less inner loop from borrowing an enclosing loop's ctx.
        let mut real_loops = self.loops.iter().filter(|c| !c.is_switch);
        let Some(ctx) = real_loops.next_back() else {
            return false;
        };
        if real_loops.next().is_some() {
            return false;
        }
        let carry = &ctx.carry;
        let Some(summary) = &carry.summary else {
            return false;
        };
        let Some((body_lo, body_hi)) = carry.body_token_range else {
            return false;
        };
        if local.declaration.end > carry.body_start_byte
            || summary.declared.contains(name)
            || (summary.falls_through && !summary.must_assigned.contains(name))
        {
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
