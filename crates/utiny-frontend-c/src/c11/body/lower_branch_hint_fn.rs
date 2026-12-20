//! GNU branch-hint builtins (`__builtin_expect`, `__builtin_unreachable`),
//! split out of `lower_call.rs` to keep that dispatcher within budget.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `__builtin_expect(a, b)` folds to `a` — `b` is a pure compile-time
    /// branch-prediction hint and is never evaluated — and
    /// `__builtin_unreachable()` produces no value and no code.
    pub(super) fn lower_branch_hint_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if name == "__builtin_expect" {
            let Some(first) = args.first() else {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-CALL-TYPE",
                    "type_check",
                    "__builtin_expect requires an operand",
                ));
            };
            return self.lower_expr(first);
        }
        // `__builtin_unreachable()` is `void` (clang: it may only appear as a
        // statement). Reporting the historic fake `Int` here promised a stack
        // value the lowering never pushed, which tripped E-IR-SHAPE
        // ("operand stack does not match...") on the kernel nospec-branch.h
        // shape `if (!compatible) __builtin_unreachable();` as soon as the
        // surrounding `__builtin_types_compatible_p` stopped failing at parse
        // time (W9-D baseline, probes B/C/B4: non-constant conditions failed
        // identically, so this never depended on constant folding).
        Ok(C11Type::Void)
    }

    /// True when `expr` is a direct call that never returns:
    /// `__builtin_unreachable()` or a function declared `noreturn`.
    pub(super) fn expr_never_returns(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Call(callee, _, _) => match callee.as_ref() {
                Expr::Var(name, _) => {
                    name == "__builtin_unreachable"
                        || self.env.fn_attrs.get(name).is_some_and(|a| a.noreturn)
                }
                _ => false,
            },
            Expr::Cast(_, inner, _) => self.expr_never_returns(inner),
            Expr::Comma(_, right, _) => self.expr_never_returns(right),
            _ => false,
        }
    }

    /// Ends the current block after a non-returning statement. The IR has no
    /// unreachable terminator, so an unreachable `return` carrying a zero
    /// value satisfies the verifier; execution never reaches it.
    pub(super) fn emit_unreachable_return_terminator(
        &mut self,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if self.current.is_none() {
            return Ok(());
        }
        if self.return_type == C11Type::Void || self.return_type.is_poisoned() {
            self.end(TerminatorV2::Return { count: 0 });
            return Ok(());
        }
        let ret_ty = self.return_type.clone();
        let slot = self.alloc_slot(&ret_ty, span.clone())?;
        let ir_ty = self.env.intern_ir(&ret_ty);
        self.emit(InstructionV2::ZeroInit(ir_ty));
        self.emit(InstructionV2::StoreLocal(slot));
        self.emit(InstructionV2::LoadLocal(slot));
        self.end(TerminatorV2::Return { count: 1 });
        Ok(())
    }
}
