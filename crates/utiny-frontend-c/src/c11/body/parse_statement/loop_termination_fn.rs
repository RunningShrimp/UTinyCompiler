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
        self.const_int_for_truth(expr).map(|v| v != 0)
    }

    /// Typed integer value for condition folding. Mirrors
    /// `Expr::const_int_value` but also resolves read-only file-scope integer
    /// objects and applies the C conversion of `Expr::Cast` to the target
    /// width/signedness, so `(char)256` cannot inherit its operand's truth.
    /// Local/parameter shadows and volatile objects are never folded.
    fn const_int_for_truth(&mut self, expr: &Expr) -> Option<i128> {
        match expr {
            Expr::Var(name, _) => {
                if self.is_local_or_param(name) {
                    return None;
                }
                if let Some(v) = expr.const_int_value(self.env) {
                    return Some(v);
                }
                self.const_int_object_value(name)
            }
            Expr::Cast(to, inner, _) if to.is_integer() => {
                let v = self.const_int_for_truth(inner)?;
                cast_int_to_type(to, v, self.env)
            }
            Expr::Unary(UnaryOp::Not, inner, _) => {
                Some(i128::from(self.const_int_for_truth(inner)? == 0))
            }
            Expr::Binary(BinOp::Or, l, r, _) => match (self.const_truth(l), self.const_truth(r)) {
                (Some(true), _) | (_, Some(true)) => Some(1),
                (Some(false), Some(false)) => Some(0),
                _ => None,
            },
            Expr::Binary(BinOp::And, l, r, _) => match (self.const_truth(l), self.const_truth(r)) {
                (Some(false), _) | (_, Some(false)) => Some(0),
                (Some(true), Some(true)) => Some(1),
                _ => None,
            },
            _ if self.has_shadowed_var(expr) => None,
            _ => expr.const_int_value(self.env),
        }
    }

    /// True when any `Var` inside the const-foldable shape of `expr` names a
    /// visible local, parameter or static local. `Expr::const_int_value`
    /// resolves `Var` against `enum_consts`/`constexpr_vals` without scope,
    /// so the fallback must not fold expressions containing a shadowed name.
    fn has_shadowed_var(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Var(name, _) => self.is_local_or_param(name),
            Expr::Cast(_, inner, _) | Expr::Unary(_, inner, _) => self.has_shadowed_var(inner),
            Expr::Binary(_, l, r, _) | Expr::CondOmitted(l, r, _) => {
                self.has_shadowed_var(l) || self.has_shadowed_var(r)
            }
            Expr::Ternary(c, y, n, _) => {
                self.has_shadowed_var(c) || self.has_shadowed_var(y) || self.has_shadowed_var(n)
            }
            _ => false,
        }
    }

    /// True when the visible binding for `name` is a parameter or block/local
    /// declaration rather than the prologue's shared global cell binding.
    fn is_local_or_param(&self, name: &str) -> bool {
        if !self.var_resolves_to_local(name) {
            return false;
        }
        let Some(loc) = self.find_local(name) else {
            return false;
        };
        if !loc.is_static_or_global || loc.is_param {
            return true;
        }
        !self
            .symbols
            .globals
            .iter()
            .any(|gv| gv.name == name && gv.span == loc.declaration)
    }

    /// Resolves a `const` non-`volatile` integer file-scope object with a
    /// constant initializer, converting the initializer to the object type.
    /// Mutable, volatile and shadowed globals stay runtime state.
    fn const_int_object_value(&mut self, name: &str) -> Option<i128> {
        let (init, ty) = {
            let gv = self.symbols.globals.iter().rev().find(|gv| {
                gv.name == name
                    && gv.quals.is_const
                    && !gv.quals.is_volatile
                    && !gv.is_extern_interface
                    && gv.ty.is_integer()
            })?;
            (gv.init_tokens.clone()?, gv.ty.clone())
        };
        let mut index = 0usize;
        let value =
            parse_const_i128(&init, &mut index, self.file, self.source_len, self.env).ok()?;
        if index != init.len() {
            return None;
        }
        cast_int_to_type(&ty, value, self.env)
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
                TerminatorV2::AsmGoto {
                    targets,
                    fallthrough,
                    ..
                } => {
                    work.extend(targets.iter().copied());
                    work.push(*fallthrough);
                }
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

    /// True when a block reachable from the loop head still carries the
    /// placeholder self-jump emitted for a forward `goto` label block that
    /// has not been bound to a parsed label yet. Such a `goto` can leave an
    /// otherwise constant-true loop, so termination is declined (the parent
    /// commit's conservative diagnostic).
    pub(super) fn loop_has_unresolved_goto_escape(&self, head: Option<usize>) -> bool {
        let reachable = self.blocks_reachable_from(head);
        self.labels.values().any(|&block| {
            reachable.contains(&block)
                && self.blocks.get(block).is_some_and(
                    |ir| matches!(ir.terminator, TerminatorV2::Jump { target } if target == block),
                )
        })
    }
}

/// Applies the C integer conversion to `value` for target type `to`: `_Bool`
/// maps non-zero to 1, other integer types truncate to their width and sign
/// extend signed targets. Unknown target shapes stay non-constant.
fn cast_int_to_type(to: &C11Type, value: i128, env: &C11TypeEnv) -> Option<i128> {
    if matches!(to.strip_aligned(), C11Type::Bool) {
        return Some(i128::from(value != 0));
    }
    let (w, signed) = to.int_info(env)?;
    let width = w.bits();
    let raw = utiny_core::numerics::truncate_bits(value as u64, width);
    Some(if signed {
        i128::from(utiny_core::numerics::sign_extend(raw, width))
    } else {
        i128::from(raw)
    })
}
