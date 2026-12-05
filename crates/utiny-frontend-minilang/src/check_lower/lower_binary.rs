use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: &Range<usize>,
        expected: Option<MiniType>,
    ) -> ExprResult {
        // Short-circuit `&&` and `||`
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            if self.emit_ir && !self.terminated {
                let tmp_slot = self.alloc_slot(span, MiniType::Bool);
                let lres = self.lower_expr(lhs, Some(MiniType::Bool));
                if lres.ty == MiniType::Error {
                    self.emit_ir = false;
                    let suppressed = self.record_cascade_once(&lres);
                    let _ = self.lower_expr(rhs, Some(MiniType::Bool));
                    return suppressed;
                }
                if lres.ty != MiniType::Bool {
                    let fp = self.emit_binop_error(op, lres.ty, MiniType::Bool, &lhs.span);
                    self.emit_ir = false;
                    let _ = self.lower_expr(rhs, Some(MiniType::Bool));
                    return ExprResult::error(Some(fp), true);
                }
                let short_blk = self.new_block();
                let rhs_blk = self.new_block();
                let merge_blk = self.new_block();
                if op == BinaryOp::And {
                    self.finish_block(TerminatorV2::Branch {
                        if_true: rhs_blk,
                        if_false: short_blk,
                    });
                } else {
                    self.finish_block(TerminatorV2::Branch {
                        if_true: short_blk,
                        if_false: rhs_blk,
                    });
                }

                self.switch_to(short_blk);
                self.push_inst(InstructionV2::ConstBool(op == BinaryOp::Or));
                if let Some(s) = tmp_slot {
                    self.push_inst(InstructionV2::StoreLocal(s));
                }
                self.finish_block(TerminatorV2::Jump { target: merge_blk });

                self.switch_to(rhs_blk);
                let rres = self.lower_expr(rhs, Some(MiniType::Bool));
                if rres.ty == MiniType::Error {
                    self.emit_ir = false;
                    return self.record_cascade_once(&rres);
                }
                if rres.ty != MiniType::Bool {
                    let fp = self.emit_binop_error(op, MiniType::Bool, rres.ty, &rhs.span);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                if let Some(s) = tmp_slot {
                    self.push_inst(InstructionV2::StoreLocal(s));
                }
                self.finish_block(TerminatorV2::Jump { target: merge_blk });

                self.switch_to(merge_blk);
                if let Some(s) = tmp_slot {
                    self.push_inst(InstructionV2::LoadLocal(s));
                }
                return ExprResult::ok(MiniType::Bool);
            } else {
                let lres = self.lower_expr(lhs, Some(MiniType::Bool));
                let rres = self.lower_expr(rhs, Some(MiniType::Bool));
                if lres.ty == MiniType::Error {
                    return self.record_cascade_once(&lres);
                }
                if rres.ty == MiniType::Error {
                    return self.record_cascade_once(&rres);
                }
                if lres.ty != MiniType::Bool || rres.ty != MiniType::Bool {
                    let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
                    return ExprResult::error(Some(fp), true);
                }
                return ExprResult::ok(MiniType::Bool);
            }
        }

        // Contextual typing for integer literals in binary ops: if one side is an int literal
        // and the other side is a typed variable/expression (e.g. `i64`), match the peer type.
        let lhs_is_int_lit = is_int_literal(lhs);
        let rhs_is_int_lit = is_int_literal(rhs);
        let lhs_hint = if matches!(
            op,
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem
        ) {
            expected.filter(|t| t.is_integer())
        } else {
            None
        };
        let lhs_hint = if lhs_is_int_lit && !rhs_is_int_lit {
            self.peek_expr_int_type(rhs).or(lhs_hint)
        } else {
            lhs_hint
        };

        let lres = self.lower_expr(lhs, lhs_hint);
        let rhs_hint = if lres.ty.is_integer() {
            Some(lres.ty)
        } else {
            lhs_hint
        };
        let rres = self.lower_expr(rhs, rhs_hint);

        if lres.ty == MiniType::Error {
            self.emit_ir = false;
            return self.record_cascade_once(&lres);
        }
        if rres.ty == MiniType::Error {
            self.emit_ir = false;
            return self.record_cascade_once(&rres);
        }

        if lres.ty != rres.ty {
            let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
            self.emit_ir = false;
            return ExprResult::error(Some(fp), true);
        }

        let op_ty = lres.ty;
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                match op_ty {
                    MiniType::I32 | MiniType::I64 => {
                        if matches!(op, BinaryOp::Div | BinaryOp::Rem)
                            && matches!(rhs.kind, ExprKind::IntLit(0))
                        {
                            self.op_counter += 1;
                            let mut diag = Diagnostic::user_source_with_span(
                                "E-CHECK-DIV-ZERO",
                                "type_check",
                                "compile-time integer division or remainder by zero",
                                self.span(span),
                                "use a non-zero divisor",
                            );
                            diag.anchor =
                                Some(format!("fn:{}/div_zero:{}", self.fn_name, self.op_counter));
                            let fp = self.env.push_diag(*diag);
                            self.emit_ir = false;
                            return ExprResult::error(Some(fp), true);
                        }
                        let ir_ty = self.env.ir_type(op_ty).unwrap();
                        let iop = match op {
                            BinaryOp::Add => IntOp::Add,
                            BinaryOp::Sub => IntOp::Sub,
                            BinaryOp::Mul => IntOp::Mul,
                            BinaryOp::Div => IntOp::Div,
                            BinaryOp::Rem => IntOp::Rem,
                            _ => unreachable!(),
                        };
                        self.push_inst(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: iop,
                            overflow: OverflowMode::Checked,
                            source: self.span(span),
                        });
                        ExprResult::ok(op_ty)
                    }
                    MiniType::F64 if op != BinaryOp::Rem => {
                        let ir_ty = self.env.table.f64_id();
                        let fop = match op {
                            BinaryOp::Add => FloatOp::Add,
                            BinaryOp::Sub => FloatOp::Sub,
                            BinaryOp::Mul => FloatOp::Mul,
                            BinaryOp::Div => FloatOp::Div,
                            _ => unreachable!(),
                        };
                        self.push_inst(InstructionV2::FloatOpAt {
                            ty: ir_ty,
                            op: fop,
                            source: self.span(span),
                        });
                        ExprResult::ok(MiniType::F64)
                    }
                    _ => {
                        let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
                        self.emit_ir = false;
                        ExprResult::error(Some(fp), true)
                    }
                }
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let Some(ir_ty) = self.env.ir_type(op_ty) else {
                    self.emit_ir = false;
                    return ExprResult::error(None, true);
                };
                let cop = if op == BinaryOp::Eq {
                    CompareOpV2::Eq
                } else {
                    CompareOpV2::Ne
                };
                self.push_inst(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cop,
                    source: self.span(span),
                });
                ExprResult::ok(MiniType::Bool)
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                if !op_ty.is_numeric() {
                    let fp = self.emit_binop_error(op, lres.ty, rres.ty, span);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                let ir_ty = self.env.ir_type(op_ty).unwrap();
                let cop = match op {
                    BinaryOp::Lt => CompareOpV2::Lt,
                    BinaryOp::Le => CompareOpV2::Le,
                    BinaryOp::Gt => CompareOpV2::Gt,
                    BinaryOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                self.push_inst(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cop,
                    source: self.span(span),
                });
                ExprResult::ok(MiniType::Bool)
            }
            BinaryOp::And | BinaryOp::Or => unreachable!(),
        }
    }

    fn peek_expr_int_type(&self, expr: &Expr) -> Option<MiniType> {
        match &expr.kind {
            ExprKind::Ident(name) => self
                .lookup_var(name)
                .map(|v| v.ty)
                .filter(|t| t.is_integer()),
            ExprKind::Cast {
                target: CastTarget::I64,
                ..
            } => Some(MiniType::I64),
            ExprKind::Cast {
                target: CastTarget::I32,
                ..
            } => Some(MiniType::I32),
            _ => None,
        }
    }
}
