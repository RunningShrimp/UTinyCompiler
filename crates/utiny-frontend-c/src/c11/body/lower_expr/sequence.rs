use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_sequence_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Unary(op, inner, span) => self.lower_unary(*op, inner, span),
            Expr::Binary(BinOp::And, l, r, span) => self.lower_logical(l, r, false, span),
            Expr::Binary(BinOp::Or, l, r, span) => self.lower_logical(l, r, true, span),
            Expr::Binary(op, l, r, span) => self.lower_binary(*op, l, r, span),
            Expr::Ternary(cond, yes, no, span) => self.lower_ternary(cond, yes, no, span),
            Expr::CondOmitted(a, b, span) => self.lower_cond_omitted(a, b, span),
            Expr::Comma(l, r, _) => {
                let lty = self.lower_expr(l)?;
                if lty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.lower_expr(r)
            }
            Expr::PostIncDec(target, is_inc, span) => {
                let old_ty = self.lower_expr(target)?;
                let old_slot = self.alloc_slot(&old_ty, span.clone())?;
                self.emit(InstructionV2::StoreLocal(old_slot));
                let op = if *is_inc { BinOp::Add } else { BinOp::Sub };
                let one = Expr::IntLit(C11Type::Int, 1, span.clone());
                let new_ty = self.lower_assignment(target, Some(op), &one, span)?;
                if new_ty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.emit(InstructionV2::LoadLocal(old_slot));
                Ok(old_ty)
            }
            Expr::Assign(lhs, compound, rhs, span) => {
                self.lower_assignment(lhs, *compound, rhs, span)
            }
            Expr::Call(callee, args, span) => self.lower_call(callee, args, span),
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}
