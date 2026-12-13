use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Converts an already-evaluated value of type `ty` on the stack to its Display string.
    pub(super) fn display_value_of(&mut self, ty: &Ty, expr: &Expr) {
        match ty {
            Ty::Bool => {
                let true_b = self.new_block();
                let false_b = self.new_block();
                let end_b = self.new_block();
                let slot = self.new_cell_slot(&Ty::String);
                self.alloc_cell(slot);
                self.branch(true_b, false_b);
                self.set_block(true_b);
                self.const_string("true");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(false_b);
                self.const_string("false");
                self.store_slot(slot);
                self.jump(end_b);
                self.set_block(end_b);
                self.load_slot(slot);
            }
            Ty::Char => {
                self.emit(Inst::CastAt {
                    from: self.cx.table.i32_id(),
                    to: self.cx.table.string_id(),
                    mode: CastMode::RuneToString,
                    source: expr.span.clone(),
                });
            }
            t if t.is_int() => {
                let signed = !matches!(t, Ty::Int(k) if !k.is_signed());
                if signed {
                    self.emit_cast(ty, &Ty::Int(super::super::types::IntKind::I64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatI64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                } else {
                    self.emit_cast(ty, &Ty::Int(super::super::types::IntKind::U64));
                    self.emit(Inst::BuiltinAt {
                        op: StdlibBuiltinOp::FormatU64,
                        aux_ty: None,
                        source: expr.span.clone(),
                    });
                }
            }
            t if t.is_float() => {
                // Float Display: widen to f64 and use the shared formatter.
                self.emit_cast(ty, &Ty::Float(super::super::types::FloatKind::F64));
                self.emit(Inst::BuiltinAt {
                    op: StdlibBuiltinOp::FormatF64,
                    aux_ty: None,
                    source: expr.span.clone(),
                });
            }
            _ => {
                self.emit(Inst::Drop);
                self.const_string("<value>");
            }
        }
    }

    /// Converts a Debug value to String (`{:?}`).
    pub(super) fn lower_debug_value(&mut self, arg: &Expr, aty: &Ty, expr: &Expr) {
        let base = peel_ty(aty);
        match &base {
            Ty::Vec(_) | Ty::Slice(_) => {
                // "[a, b, c]"
                let elem = match &base {
                    Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&base);
                let v_slot = self.new_cell_slot(&base);
                self.alloc_cell(v_slot);
                self.lower_expr(arg);
                self.store_slot(v_slot);
                let acc = self.new_cell_slot(&Ty::String);
                self.alloc_cell(acc);
                self.const_string("[");
                self.store_slot(acc);
                let idx_slot = self.new_cell_slot(&Ty::Int(super::super::types::IntKind::I64));
                self.alloc_cell(idx_slot);
                self.const_i64(0);
                self.store_slot(idx_slot);
                let test_b = self.new_block();
                let body_b = self.new_block();
                let end_b = self.new_block();
                self.jump(test_b);
                self.set_block(test_b);
                self.load_slot(idx_slot);
                self.load_slot(v_slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Lt,
                    source: expr.span.clone(),
                });
                self.branch(body_b, end_b);
                self.set_block(body_b);
                // ", " separator when idx > 0
                self.load_slot(idx_slot);
                self.const_i64(0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Gt,
                    source: expr.span.clone(),
                });
                let sep_b = self.new_block();
                let nosep_b = self.new_block();
                self.branch(sep_b, nosep_b);
                self.set_block(sep_b);
                self.load_slot(acc);
                self.const_string(", ");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
                self.store_slot(acc);
                self.jump(nosep_b);
                self.set_block(nosep_b);
                // element display
                self.load_slot(acc);
                self.load_slot(v_slot);
                self.load_slot(idx_slot);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: expr.span.clone(),
                });
                self.display_value_of(&elem, expr);
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
                self.store_slot(acc);
                // idx += 1
                self.load_slot(idx_slot);
                self.const_i64(1);
                self.emit(Inst::IntOpAt {
                    ty: self.cx.table.i64_id(),
                    op: IntOp::Add,
                    overflow: utiny_ir::v2::OverflowMode::Wrapping,
                    source: expr.span.clone(),
                });
                self.store_slot(idx_slot);
                self.jump(test_b);
                self.set_block(end_b);
                self.load_slot(acc);
                self.const_string("]");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
            }
            Ty::String | Ty::Str => {
                self.lower_expr(arg);
                let s_slot = self.new_cell_slot(&Ty::String);
                self.alloc_cell(s_slot);
                self.store_slot(s_slot);
                self.const_string("\"");
                self.load_slot(s_slot);
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
                self.const_string("\"");
                self.emit(Inst::StringConcatAt {
                    source: expr.span.clone(),
                });
            }
            _ => {
                self.lower_display_value(arg, &base, expr);
            }
        }
    }

    // ------------------------------------------------------------------
    // Derived comparison fns
    // ------------------------------------------------------------------

    pub(super) fn eq_fn_for(&mut self, ty: &Ty) -> usize {
        if let Some(&idx) = self.cx.eq_fns.get(ty) {
            return idx;
        }
        // Default: use VM structural equality via CompareAt (valid for comparable types).
        // Generate a tiny wrapper fn so user-defined derive(PartialEq) semantics hold.
        let ty_id = self.ty_id(ty);
        let blocks = vec![BlockIrV2 {
            instructions: vec![
                Inst::LoadLocal(0),
                Inst::LoadLocal(1),
                Inst::CompareAt {
                    ty: ty_id,
                    op: CompareOpV2::Eq,
                    source: dummy_span(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }];
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__eq_{}", ty_id.0),
            params: vec![ty_id, ty_id],
            results: vec![self.cx.table.bool_id()],
            entry: 0,
            blocks,
        });
        self.cx.eq_fns.insert(ty.clone(), idx);
        idx
    }

    pub(super) fn cmp_fn_for(&mut self, ty: &Ty) -> usize {
        if let Some(&idx) = self.cx.cmp_fns.get(ty) {
            return idx;
        }
        let idx = self.build_cmp_fn(ty);
        self.cx.cmp_fns.insert(ty.clone(), idx);
        idx
    }
}
