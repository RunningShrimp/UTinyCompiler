use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_unary_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::BuiltinComplex(r, i) => {
                let comp = self
                    .env
                    .underlying(target_ty)
                    .complex_component()
                    .expect("complex");
                self.emit_expr(r, &comp)?;
                self.emit_expr(i, &comp)?;
                let ir_ty = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Make,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinReal(arg) => {
                let cty = arg.concrete_ty();
                self.emit_expr(arg, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let ir_ty = self.env.intern_ir(&u);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Real,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinImag(arg) => {
                let cty = arg.concrete_ty();
                self.emit_expr(arg, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let ir_ty = self.env.intern_ir(&u);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Imag,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::Convert { target, inner } => {
                let src_ty = inner.concrete_ty();
                self.emit_expr(inner, &src_ty)?;
                let src_u = self.emit_unwrap_to_underlying(&src_ty);
                let tgt_u = self.env.underlying(target).clone();
                let from_ir = self.env.intern_ir(&src_u);
                let to_ir = self.env.intern_ir(&tgt_u);
                if from_ir != to_ir {
                    let is_bytes =
                        |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Uint8);
                    let is_runes =
                        |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Int32);
                    let mode = if src_u == GoType::String && is_bytes(&tgt_u) {
                        CastMode::StringToBytes
                    } else if is_bytes(&src_u) && tgt_u == GoType::String {
                        CastMode::BytesToString
                    } else if src_u == GoType::String && is_runes(&tgt_u) {
                        CastMode::StringToRunes
                    } else if is_runes(&src_u) && tgt_u == GoType::String {
                        CastMode::RunesToString
                    } else if src_u.is_integer() && tgt_u == GoType::String {
                        CastMode::RuneToString
                    } else if src_u.is_integer() && tgt_u.is_integer() {
                        CastMode::IntToInt
                    } else if src_u.is_integer() && tgt_u.is_float() {
                        CastMode::IntToFloat
                    } else if src_u.is_float() && tgt_u.is_integer() {
                        CastMode::FloatToIntGo
                    } else if src_u.is_float() && tgt_u.is_float() {
                        CastMode::FloatToFloat
                    } else {
                        CastMode::ComplexToComplex
                    };
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode,
                        source: self.span(&expr.span),
                    });
                }
                self.emit_wrap_from_underlying(target);
                Ok(())
            }
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => {
                self.emit_expr(operand, target_ty)?;
                let u = self.emit_unwrap_to_underlying(target_ty);
                let ir_ty = self.env.intern_ir(&u);
                match op {
                    UnaryOp::Plus => {}
                    UnaryOp::Not => self.emit(InstructionV2::Not),
                    UnaryOp::BitNot => self.emit(InstructionV2::IntOpAt {
                        ty: ir_ty,
                        op: IntOp::BitNot,
                        overflow: OverflowMode::Wrapping,
                        source: self.span(op_span),
                    }),
                    UnaryOp::Neg => {
                        if u.is_complex() {
                            self.emit(InstructionV2::ComplexOpAt {
                                ty: ir_ty,
                                op: ComplexOp::Neg,
                                source: self.span(op_span),
                            });
                        } else if u.is_float() {
                            self.emit(InstructionV2::FloatOpAt {
                                ty: ir_ty,
                                op: FloatOp::Neg,
                                source: self.span(op_span),
                            });
                        } else {
                            self.emit(InstructionV2::IntOpAt {
                                ty: ir_ty,
                                op: IntOp::Neg,
                                overflow: OverflowMode::Wrapping,
                                source: self.span(op_span),
                            });
                        }
                    }
                }
                self.emit_wrap_from_underlying(target_ty);
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}
