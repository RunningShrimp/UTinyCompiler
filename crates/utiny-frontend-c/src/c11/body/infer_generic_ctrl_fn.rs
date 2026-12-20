//! Type of a `_Generic` controlling expression (C11 6.5.1.1p2): the shared
//! static typer's type after the lvalue conversion and the array/function
//! to-pointer conversions, plus the one shape that typer cannot see without
//! lowering — a GNU statement expression.

use super::*;

mod stmt_expr_fn;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// W9L-E1: the hand-written inference that lived here typed every
    /// statement expression `int` (kernel `__local_lock_acquire`: 603 of the
    /// 810 probed TUs) and every name it did not know `int` as well, which
    /// silently matched an `int` association. `Err` when the type is not
    /// known.
    pub(super) fn infer_generic_ctrl_type(&mut self, expr: &Expr) -> C11Result<C11Type> {
        let raw = match expr {
            Expr::StatementExpression { body, .. } => self.stmt_expr_static_ty(body),
            // `size_t`-sized for `sizeof`, but its own type for a `_Generic`
            // (C11 6.5.1.1p3 does not list it with `void *`).
            Expr::Nullptr(_) => Some(C11Type::Nullptr),
            // A function designator converts to a function pointer (C11
            // 6.3.2.1p2); the typer only types calls.
            Expr::Var(name, _) => self.expr_static_ty(expr).or_else(|| {
                self.visible.get(name.as_str()).map(|sig| C11Type::FuncPtr {
                    params: sig.params.clone(),
                    return_type: Box::new(sig.return_type.clone()),
                    is_variadic: sig.is_variadic,
                })
            }),
            other => self.expr_static_ty(other),
        };
        let Some(raw) = raw else {
            return Err(self.untyped_operand_error(
                expr,
                &expr.span(),
                "_Generic controlling expression",
                "_Generic controlling expression",
            ));
        };
        // C11 6.5.1.1p2: array-to-pointer conversion. A decayed array local
        // carries its declarator qualifiers (ATTRIBUTE_GROUPS' `*const`)
        // exactly as lower_expr_decayed's decay does.
        let quals = match expr {
            Expr::Var(name, _) => self
                .find_local(name)
                .map_or(Qualifiers::default(), |l| l.quals),
            _ => Qualifiers::default(),
        };
        Ok(match raw {
            C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
                C11Type::Pointer {
                    target: elem,
                    quals,
                }
            }
            other => other,
        })
    }
}
