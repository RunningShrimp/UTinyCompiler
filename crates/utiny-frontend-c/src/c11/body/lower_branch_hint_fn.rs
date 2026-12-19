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
}
