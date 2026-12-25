//! Scalar/pointer `"m"` asm input lowering and lvalue classification (r19-c1i).

use super::*;
use utiny_ir::v2::types::TypeId;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Whether `expr` is an lvalue shape (C11 6.5.2, 6.5.2.5). A member
    /// access is an lvalue only when its base is (`f().x` is not, clang
    /// rejects it for `m`); `->`, subscript and `*` are always lvalues.
    /// `_Generic` selects the lvalue-ness of its chosen association, matching
    /// clang. String literals are array lvalues (routed to the array path);
    /// compound literals are lvalues (C11 6.5.2.5p4).
    pub(super) fn asm_input_lvalue(&mut self, expr: &Expr) -> C11Result<bool> {
        Ok(match expr {
            Expr::Var(name, _) => {
                self.enum_const_resolves(name).is_none()
                    && !(self.find_local(name).is_none()
                        && self.visible.contains_key(name.as_str()))
            }
            Expr::Field(base, ..) => self.asm_input_lvalue(base)?,
            Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..) => true,
            Expr::CompoundLiteral(..) | Expr::StringLit(..) | Expr::WideStringLit(..) => true,
            Expr::Generic { ctrl, assocs, span } => {
                let chosen = self.select_generic_expr(ctrl, assocs, span)?;
                self.asm_input_lvalue(&chosen)?
            }
            _ => false,
        })
    }

    /// A scalar or pointer lvalue `"m"` input addresses the original object
    /// (`lower_addr_of`) and carries the pointee type, exactly like an output
    /// operand; qualifiers keep the output operand's handling.
    pub(super) fn lower_scalar_memory_input(
        &mut self,
        expr: &Expr,
    ) -> C11Result<(TypeId, C11Type)> {
        let Some(ty) = self.expr_static_ty(expr) else {
            return Err(
                self.asm_operand_error(expr, "asm memory operand must have a complete object type")
            );
        };
        match ty.strip_aligned() {
            C11Type::Void | C11Type::IncompleteArray(..) | C11Type::Vla(..) => {
                return Err(c11_error(
                    self.file,
                    expr.span(),
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "cannot use an incomplete type as an asm memory operand",
                ));
            }
            C11Type::Error | C11Type::Nullptr => {
                return Err(self.asm_operand_error(
                    expr,
                    "asm memory operand must have a complete object type",
                ));
            }
            _ => {}
        }
        let ptr_ty = self.lower_addr_of(expr, &expr.span())?;
        let C11Type::Pointer { ref target, .. } = ptr_ty else {
            return Err(self.asm_operand_error(expr, "asm memory operand must be addressable"));
        };
        let ty = self.env.intern_ir(target);
        Ok((ty, ptr_ty))
    }

    /// `lower_addr_of` fallback for shapes it does not match directly:
    /// `_Generic` forwards to the selected association so an lvalue selected
    /// by `_Generic` is addressable (clang agrees); anything else keeps the
    /// original diagnostic.
    pub(super) fn lower_unhandled_addr_of(
        &mut self,
        expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Generic {
            ctrl,
            assocs,
            span: gspan,
        } = expr
        {
            let chosen = self.select_generic_expr(ctrl, assocs, gspan)?;
            return self.lower_addr_of(&chosen, &chosen.span());
        }
        Err(c11_error(
            self.file,
            span.clone(),
            "E-C11-LVALUE",
            "type_check",
            "operand of '&' must be an addressable lvalue",
        ))
    }
}
