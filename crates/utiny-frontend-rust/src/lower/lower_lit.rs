use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_lit(&mut self, lit: &LitExpr, ty: &Ty) {
        match lit {
            LitExpr::Bool(b) => self.const_bool(*b),
            LitExpr::Int { value, .. } => self.const_int(ty, *value),
            LitExpr::Float { bits, .. } => {
                let id = self.ty_id(ty);
                // `bits` always carries the f64 bit pattern produced by the lexer.
                // A `f32`-typed literal must be narrowed numerically before emission:
                // the VM materializes F32 constants with `f32::from_bits(bits as u32)`,
                // so handing it raw f64 bits would reinterpret the low half as garbage.
                let value_bits = if matches!(ty, Ty::Float(super::super::types::FloatKind::F32)) {
                    u64::from((f64::from_bits(*bits) as f32).to_bits())
                } else {
                    *bits
                };
                self.emit(Inst::ConstFloat {
                    ty: id,
                    bits: value_bits,
                });
            }
            LitExpr::Char(c) => self.const_int(&Ty::Char, i128::from(*c as u32)),
            LitExpr::Byte(b) => {
                self.const_int(&Ty::Int(super::super::types::IntKind::U8), i128::from(*b))
            }
            LitExpr::Str(s) => self.const_string(s),
            LitExpr::ByteStr(bs) => self.emit(Inst::ConstString(bs.clone())),
        }
    }

    pub(super) fn lower_path_value(
        &mut self,
        segments: &[super::super::ast::PathSegment],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        let names: Vec<String> = segments.iter().map(|s| s.name.clone()).collect();
        if names.len() == 1 {
            let name = &names[0];
            if let Some(slot) = self.slot_of(name) {
                self.load_slot(slot);
                return;
            }
            match name.as_str() {
                "true" => {
                    self.const_bool(true);
                    return;
                }
                "false" => {
                    self.const_bool(false);
                    return;
                }
                "None" => {
                    let id = self.ty_id(ty);
                    self.emit(Inst::MakeTaggedEnum {
                        ty: id,
                        variant_idx: 1,
                    });
                    return;
                }
                _ => {}
            }
        }
        // Const / unit-variant / unit-struct / fn values.
        match self.call_target(span) {
            Some(Callee::VariantCtor {
                enum_id,
                variant_idx,
            }) => {
                let enum_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: enum_ty,
                    variant_idx,
                });
                let _ = enum_id;
            }
            Some(Callee::StructCtor { .. }) | Some(Callee::Fn { .. }) => {
                // Referencing a fn/ctor as a value: ConstFunc pointer.
                let id = self.ty_id(ty);
                if let Some(Callee::Fn { id: fid, args }) = self.call_target(span) {
                    let fidx = self.cx.fn_index_for(self.prog, fid, &args);
                    self.emit(Inst::ConstFunc {
                        ty: id,
                        function: fidx,
                    });
                } else {
                    self.emit_zero_value(ty);
                }
            }
            _ => {
                // Consts and unit structs.
                if let Some(v) = self.lookup_const_int(&names) {
                    self.const_int(ty, v);
                    return;
                }
                if let Ty::Struct { .. } = ty {
                    let id = self.ty_id(ty);
                    self.emit(Inst::MakeStruct { ty: id });
                    return;
                }
                self.emit_zero_value(ty);
            }
        }
    }

    fn lookup_const_int(&self, names: &[String]) -> Option<i128> {
        if names.len() != 1 {
            return None;
        }
        let mut cur = self.fdef.module.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                if let Some(&cid) = scope.consts.get(&names[0]) {
                    return self.prog.consts[cid].int_val;
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }

    // ------------------------------------------------------------------
    // Operators
    // ------------------------------------------------------------------

    pub(super) fn lower_binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, expr: &Expr) {
        use BinOp::*;
        let lt = self.expr_ty(lhs);
        match op {
            And => {
                // Short-circuit: lhs && rhs.
                let rhs_block = self.new_block();
                let false_block = self.new_block();
                let end_block = self.new_block();
                let result = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(result);
                self.lower_expr(lhs);
                self.branch(rhs_block, false_block);
                self.set_block(rhs_block);
                self.lower_expr(rhs);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(false_block);
                self.const_bool(false);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            Or => {
                let rhs_block = self.new_block();
                let true_block = self.new_block();
                let end_block = self.new_block();
                let result = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(result);
                self.lower_expr(lhs);
                self.branch(true_block, rhs_block);
                self.set_block(rhs_block);
                self.lower_expr(rhs);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(true_block);
                self.const_bool(true);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                let lhs_slot = self.eval_stash(lhs);
                self.lower_expr(rhs);
                let rhs_tid = self.ty_id(&self.expr_ty(rhs));
                let tmp = self.new_raw_slot(rhs_tid);
                self.emit(Inst::StoreLocal(tmp));
                self.load_stash(lhs_slot);
                self.emit(Inst::LoadLocal(tmp));
                // Stack: [lhs, rhs]
                let cop = match op {
                    Eq => CompareOpV2::Eq,
                    Ne => CompareOpV2::Ne,
                    Lt => CompareOpV2::Lt,
                    Le => CompareOpV2::Le,
                    Gt => CompareOpV2::Gt,
                    Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                // User-defined comparisons via derived PartialOrd/PartialEq.
                if self.user_defined_cmp(&lt) {
                    if matches!(op, Eq | Ne) {
                        let eq_fn = self.eq_fn_for(&lt);
                        self.emit(Inst::CallDirect { function: eq_fn });
                        if matches!(op, Ne) {
                            self.emit(Inst::Not);
                        }
                    } else {
                        let cmp_fn = self.cmp_fn_for(&lt);
                        self.emit(Inst::CallDirect { function: cmp_fn });
                        // cmp returns i32 (-1/0/1); compare against 0.
                        self.const_int(&Ty::Int(super::super::types::IntKind::I32), 0);
                        let i32_cmp_ty = self.ty_id(&Ty::Int(super::super::types::IntKind::I32));
                        self.emit(Inst::CompareAt {
                            ty: i32_cmp_ty,
                            op: cop,
                            source: expr.span.clone(),
                        });
                    }
                    return;
                }
                let id = self.ty_id(&lt);
                self.emit(Inst::CompareAt {
                    ty: id,
                    op: cop,
                    source: expr.span.clone(),
                });
            }
            Add | Sub | Mul | Div | Rem | BitAnd | BitOr | BitXor | Shl | Shr => {
                // String concatenation.
                if matches!(op, Add) && lt == Ty::String {
                    let lhs_slot = self.eval_stash(lhs);
                    self.lower_expr(rhs);
                    self.apply_coercion(&rhs.span);
                    let tmp = self.new_raw_slot(self.cx.table.string_id());
                    self.emit(Inst::StoreLocal(tmp));
                    self.load_stash(lhs_slot);
                    self.emit(Inst::LoadLocal(tmp));
                    self.emit(Inst::StringConcatAt {
                        source: expr.span.clone(),
                    });
                    return;
                }
                let lhs_slot = self.eval_stash(lhs);
                self.lower_expr(rhs);
                let rty = self.expr_ty(rhs);
                let rty_tid = self.ty_id(&rty);
                let tmp = self.new_raw_slot(rty_tid);
                self.emit(Inst::StoreLocal(tmp));
                self.load_stash(lhs_slot);
                self.emit(Inst::LoadLocal(tmp));
                self.emit_numeric_op(op, &lt, &expr.span);
            }
        }
    }

    pub(super) fn emit_numeric_op(&mut self, op: BinOp, ty: &Ty, span: &SourceSpan) {
        let id = self.ty_id(ty);
        if ty.is_float() {
            let fop = match op {
                BinOp::Add => utiny_ir::v2::FloatOp::Add,
                BinOp::Sub => utiny_ir::v2::FloatOp::Sub,
                BinOp::Mul => utiny_ir::v2::FloatOp::Mul,
                BinOp::Div => utiny_ir::v2::FloatOp::Div,
                _ => utiny_ir::v2::FloatOp::Add,
            };
            self.emit(Inst::FloatOpAt {
                ty: id,
                op: fop,
                source: span.clone(),
            });
            return;
        }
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
            _ => IntOp::Add,
        };
        self.emit(Inst::IntOpAt {
            ty: id,
            op: iop,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: span.clone(),
        });
    }

    fn user_defined_cmp(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Struct { .. } | Ty::Enum { .. })
            && !matches!(ty, Ty::Struct { id, .. } if self.prog.structs[*id].fields.iter().any(|f| matches!(f.ty, Ty::MapEntry { .. })))
    }
}
