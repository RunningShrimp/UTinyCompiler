use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_expr_decayed(&mut self, expr: &Expr) -> C11Result<C11Type> {
        if matches!(
            expr,
            Expr::Var(..) | Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..)
        ) && self.expr_is_array_lvalue(expr)
        {
            let espan = expr.span();
            let addr_ty = self.lower_addr_of(expr, &espan)?;
            if let C11Type::Pointer {
                ref target,
                quals: pq,
            } = addr_ty
            {
                if let C11Type::Array(elem, _) = target.strip_aligned() {
                    let arr_ptr_ir = self.env.intern_ir(&addr_ty);
                    let elem_ptr_ty = C11Type::Pointer {
                        target: elem.clone(),
                        quals: pq,
                    };
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    self.emit(InstructionV2::CastAt {
                        from: arr_ptr_ir,
                        to: elem_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(&espan),
                    });
                    return Ok(elem_ptr_ty);
                }
            }
        }
        let ty = self.lower_expr(expr)?;
        if let C11Type::Vla(elem) = ty {
            let pty = C11Type::Pointer {
                target: elem,
                quals: Qualifiers::default(),
            };
            self.env.intern_ir(&pty);
            return Ok(pty);
        }
        Ok(ty)
    }
}
