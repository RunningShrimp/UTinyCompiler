use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_binary_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::Binary {
                op: BinOp::And,
                left,
                right,
                ..
            } => self.emit_logical(left, right, false),
            ExprKind::Binary {
                op: BinOp::Or,
                left,
                right,
                ..
            } => self.emit_logical(left, right, true),
            ExprKind::Binary {
                op,
                op_span,
                left,
                right,
            } => {
                let (lty, rty) = if matches!(op, BinOp::Shl | BinOp::Shr) {
                    (
                        left.ty.clone().unwrap_or(GoType::Int),
                        right.ty.clone().unwrap_or(GoType::Uint),
                    )
                } else {
                    let common = left
                        .ty
                        .clone()
                        .or_else(|| right.ty.clone())
                        .unwrap_or_else(|| left.concrete_ty());
                    (common.clone(), common)
                };
                let src = self.span(op_span);
                let is_cmp = matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                );

                self.emit_expr(left, &lty)?;
                if right.can_branch() {
                    let lslot = self.new_local(&lty, left.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(lslot));
                    self.emit_expr(right, &rty)?;
                    let rslot = self.new_local(&rty, right.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    self.emit(InstructionV2::LoadLocal(lslot));
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&lty);
                    }
                    self.emit(InstructionV2::LoadLocal(rslot));
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&rty);
                    }
                } else {
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&lty);
                    }
                    self.emit_expr(right, &rty)?;
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&rty);
                    }
                }

                if is_cmp {
                    let cmp = match op {
                        BinOp::Eq => CompareOpV2::Eq,
                        BinOp::Ne => CompareOpV2::Ne,
                        BinOp::Lt => CompareOpV2::Lt,
                        BinOp::Le => CompareOpV2::Le,
                        BinOp::Gt => CompareOpV2::Gt,
                        BinOp::Ge => CompareOpV2::Ge,
                        _ => unreachable!(),
                    };
                    let ir_ty = self.env.intern_ir(&lty);
                    self.emit(InstructionV2::CompareAt {
                        ty: ir_ty,
                        op: cmp,
                        source: src,
                    });
                    return Ok(());
                }

                let under_l = self.env.underlying(&lty).clone();
                let ir_ty = self.env.intern_ir(&under_l);
                if under_l == GoType::String && *op == BinOp::Add {
                    self.emit(InstructionV2::StringConcatAt { source: src });
                    self.emit_wrap_from_underlying(&lty);
                    return Ok(());
                }
                match op {
                    BinOp::BitClear => {
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: IntOp::BitNot,
                            overflow: OverflowMode::Wrapping,
                            source: src.clone(),
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: IntOp::BitAnd,
                            overflow: OverflowMode::Wrapping,
                            source: src,
                        });
                    }
                    _ if under_l.is_complex() => {
                        let cop = match op {
                            BinOp::Add => ComplexOp::Add,
                            BinOp::Sub => ComplexOp::Sub,
                            BinOp::Mul => ComplexOp::Mul,
                            BinOp::Div => ComplexOp::Div,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::ComplexOpAt {
                            ty: ir_ty,
                            op: cop,
                            source: src,
                        });
                    }
                    _ if under_l.is_float() => {
                        let fop = match op {
                            BinOp::Add => FloatOp::Add,
                            BinOp::Sub => FloatOp::Sub,
                            BinOp::Mul => FloatOp::Mul,
                            BinOp::Div => FloatOp::Div,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::FloatOpAt {
                            ty: ir_ty,
                            op: fop,
                            source: src,
                        });
                    }
                    _ => {
                        let iop = match op {
                            BinOp::Add => IntOp::Add,
                            BinOp::Sub => IntOp::Sub,
                            BinOp::Mul => IntOp::Mul,
                            BinOp::Div => IntOp::Div,
                            BinOp::Rem => IntOp::Rem,
                            BinOp::BitAnd => IntOp::BitAnd,
                            BinOp::BitOr => IntOp::BitOr,
                            BinOp::BitXor => IntOp::BitXor,
                            BinOp::Shl => IntOp::Shl,
                            BinOp::Shr => IntOp::Shr,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: iop,
                            overflow: OverflowMode::Wrapping,
                            source: src,
                        });
                    }
                }
                self.emit_wrap_from_underlying(&lty);
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}
