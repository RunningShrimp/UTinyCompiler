//! The diagnostic for an operand the static typer cannot type — a
//! `sizeof(expr)` operand (`sizeof_operand_ty`) or a `_Generic` controlling
//! expression: a name the expression is missing is a declaration error, any
//! other untyped shape a syntax error.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// W9-H3: never a guessed `int`.
    pub(super) fn sizeof_operand_error(
        &mut self,
        expr: &Expr,
        span: &Range<usize>,
    ) -> Box<Diagnostic> {
        self.untyped_operand_error(expr, span, "sizeof", "sizeof(expression) operand")
    }

    /// A missing name is reported by name: the operand itself, an undeclared
    /// callee, or the pointer of a `(*fp)(...)` callee (W9-J7, ruling
    /// W9-H6). `ctx` names the construct a missing name is reported in and
    /// `what` the shape that stays untyped.
    pub(in crate::c11::body) fn untyped_operand_error(
        &mut self,
        expr: &Expr,
        span: &Range<usize>,
        ctx: &str,
        what: &str,
    ) -> Box<Diagnostic> {
        // (name, is an undeclared callee). A declared function named by a
        // `(*f)(...)` callee is typed by no static rule, but is not missing.
        let missing = match expr {
            Expr::Var(name, _) => Some((name.as_str(), false)),
            Expr::Call(callee, _, _) => match callee.as_ref() {
                Expr::Var(name, _) => Some((name.as_str(), true)),
                Expr::Deref(inner, _) => match inner.as_ref() {
                    Expr::Var(name, _)
                        if self.expr_static_ty(inner).is_none()
                            && !self.env.fn_signatures.contains_key(name.as_str()) =>
                    {
                        Some((name.as_str(), false))
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        if let Some((name, is_callee)) = missing {
            let message = if is_callee {
                format!("function {name} is not declared at this point")
            } else {
                format!("unknown identifier {name} in {ctx}")
            };
            return c11_error(
                self.file,
                span.clone(),
                "E-C11-DECLARATION",
                "type_check",
                message,
            );
        }
        c11_error(
            self.file,
            span.clone(),
            "E-C11-SYNTAX",
            "parse",
            format!("unsupported {what}: its type is not known without evaluating it"),
        )
    }
}
