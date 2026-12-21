//! r18 card 32: constant-true loop termination and break reachability.
//!
//! Linux `cleanup.h` expands `scoped_guard()` / `scoped_cond_guard()` to a
//! `for` loop whose condition is always true through a file-scope `const`
//! flag (`|| !false`), and whose only `break` sits in a label block that is
//! unreachable unless the body falls through to the post `goto`. These
//! helpers evaluate that condition and check whether any recorded `break`
//! block is reachable from the loop head through real terminator edges.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when `cond` is provably non-zero on every evaluation. Extends
    /// `Expr::const_int_value` with read-only file-scope integer objects
    /// (`static const _Bool class_x_is_conditional = false;`) and boolean
    /// short-circuit identities (`x || true`, `x && false`, `!false`).
    /// Unknown operands are never folded, so `x || false` and `x && true`
    /// stay runtime conditions.
    pub(super) fn loop_condition_always_true(&mut self, cond: &Expr) -> bool {
        self.const_truth(cond) == Some(true)
    }

    fn const_truth(&mut self, expr: &Expr) -> Option<bool> {
        if let Some(v) = expr.const_int_value(self.env) {
            return Some(v != 0);
        }
        match expr {
            Expr::Var(name, _) => self.const_int_object_truth(name),
            Expr::Unary(UnaryOp::Not, inner, _) => self.const_truth(inner).map(|b| !b),
            Expr::Cast(to, inner, _) if to.is_integer() => self.const_truth(inner),
            Expr::Binary(BinOp::Or, l, r, _) => match (self.const_truth(l), self.const_truth(r)) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Expr::Binary(BinOp::And, l, r, _) => match (self.const_truth(l), self.const_truth(r)) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    /// Resolves a `const` integer file-scope object with a constant
    /// initializer. Mutable globals stay runtime state.
    fn const_int_object_truth(&mut self, name: &str) -> Option<bool> {
        let init = {
            let gv = self.symbols.globals.iter().rev().find(|gv| {
                gv.name == name
                    && gv.quals.is_const
                    && !gv.is_extern_interface
                    && gv.ty.is_integer()
            })?;
            gv.init_tokens.clone()?
        };
        let mut index = 0usize;
        let value =
            parse_const_i128(&init, &mut index, self.file, self.source_len, self.env).ok()?;
        if index != init.len() {
            return None;
        }
        Some(value != 0)
    }

    /// Blocks reachable from `root` through IR terminator edges.
    pub(super) fn blocks_reachable_from(&self, root: Option<usize>) -> BTreeSet<usize> {
        let mut reachable = BTreeSet::new();
        let Some(root) = root else {
            return reachable;
        };
        if root >= self.blocks.len() {
            return reachable;
        }
        let mut work = vec![root];
        while let Some(block) = work.pop() {
            if !reachable.insert(block) {
                continue;
            }
            let Some(ir) = self.blocks.get(block) else {
                continue;
            };
            match &ir.terminator {
                TerminatorV2::Jump { target } => work.push(*target),
                TerminatorV2::Branch { if_true, if_false } => {
                    work.push(*if_true);
                    work.push(*if_false);
                }
                TerminatorV2::AsmGoto { targets, .. } => work.extend(targets.iter().copied()),
                TerminatorV2::Return { .. } => {}
            }
        }
        reachable
    }

    /// True when any `break` block recorded for a loop is reachable from the
    /// loop head. A break inside `if (0) { label: break; }` or after a
    /// terminating `_fail;` is recorded as a block, but does not count until
    /// a reachable `goto label` actually connects to it.
    pub(super) fn loop_has_reachable_break(&self, head: Option<usize>, breaks: &[usize]) -> bool {
        if breaks.is_empty() {
            return false;
        }
        let reachable = self.blocks_reachable_from(head);
        breaks.iter().any(|block| reachable.contains(block))
    }
}
