use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_unary(&mut self, op: UnaryOp, inner: &Expr, expr: &Expr) {
        match op {
            UnaryOp::Neg => {
                self.lower_expr(inner);
                let t = self.expr_ty(inner);
                // The unary's own inferred type may be wider than the literal's
                // (expected-type propagation stops at the unary node).
                let ot = self.expr_ty(expr);
                if (t.is_numeric() || matches!(t, Ty::Bool | Ty::Char)) && ot.is_numeric() {
                    self.emit_cast(&t, &ot);
                }
                let t = if ot.is_numeric() { ot } else { t };
                let id = self.ty_id(&t);
                if t.is_float() {
                    self.emit(Inst::FloatOpAt {
                        ty: id,
                        op: utiny_ir::v2::FloatOp::Neg,
                        source: expr.span.clone(),
                    });
                } else {
                    self.emit(Inst::IntOpAt {
                        ty: id,
                        op: IntOp::Neg,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: expr.span.clone(),
                    });
                }
            }
            UnaryOp::Not => {
                self.lower_expr(inner);
                let t = self.expr_ty(inner);
                if t == Ty::Bool {
                    self.emit(Inst::Not);
                } else {
                    let id = self.ty_id(&t);
                    self.emit(Inst::IntOpAt {
                        ty: id,
                        op: IntOp::BitNot,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: expr.span.clone(),
                    });
                }
            }
            UnaryOp::Deref => {
                let inner_ty = self.expr_ty(inner);
                match &inner_ty {
                    Ty::Ref { .. } | Ty::Box(_) => {
                        let target = match &inner_ty {
                            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
                            _ => unreachable!(),
                        };
                        if matches!(target, Ty::Str) {
                            self.lower_expr(inner);
                            return;
                        }
                        if matches!(target, Ty::Slice(_) | Ty::Vec(_)) {
                            self.lower_expr(inner);
                            return;
                        }
                        self.lower_expr(inner);
                        let ptr_ty = self.ptr_ty_id(&target);
                        self.emit(Inst::LoadPtrAt {
                            ptr_ty,
                            volatile: false,
                            atomic: false,
                            source: expr.span.clone(),
                        });
                    }
                    Ty::Rc(_) => {
                        self.lower_expr(inner);
                        let rc_ty = self.ty_id(&inner_ty);
                        self.emit(Inst::RcDerefAt {
                            rc_ty,
                            source: expr.span.clone(),
                        });
                    }
                    Ty::RefGuard { elem, .. } => {
                        self.lower_expr(inner);
                        let ptr_ty = self.ptr_ty_id(elem);
                        self.emit(Inst::LoadPtrAt {
                            ptr_ty,
                            volatile: false,
                            atomic: false,
                            source: expr.span.clone(),
                        });
                    }
                    Ty::String => {
                        self.lower_expr(inner);
                    }
                    Ty::Vec(_) => {
                        self.lower_expr(inner);
                    }
                    _ => {
                        self.lower_expr(inner);
                    }
                }
            }
        }
    }

    pub(super) fn lower_assign(&mut self, op: Option<BinOp>, lhs: &Expr, rhs: &Expr) {
        // Index assignment: slice/array/map set.
        if let ExprKind::Index { receiver, index } = &lhs.kind {
            let rt = self.expr_ty(receiver);
            let base = peel_ty(&rt);
            if matches!(base, Ty::Vec(_) | Ty::Slice(_)) {
                let elem = match &base {
                    Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&base);
                if let Some(o) = op {
                    // Compound: read-modify-write.
                    self.lower_slice_value(receiver, &rt);
                    self.lower_expr(index);
                    self.emit(Inst::SliceGetAt {
                        slice_ty,
                        source: lhs.span.clone(),
                    });
                    self.lower_expr(rhs);
                    let tmp = self.new_cell_slot(&elem);
                    self.alloc_cell(tmp);
                    self.emit_numeric_op_rev(o, &elem, &lhs.span, tmp);
                    self.lower_slice_value(receiver, &rt);
                    self.lower_expr(index);
                    self.load_slot(tmp);
                    self.emit(Inst::SliceSetAt {
                        slice_ty,
                        source: lhs.span.clone(),
                    });
                } else {
                    self.lower_slice_value(receiver, &rt);
                    self.lower_expr(index);
                    self.lower_expr(rhs);
                    self.apply_coercion(&rhs.span);
                    self.emit(Inst::SliceSetAt {
                        slice_ty,
                        source: lhs.span.clone(),
                    });
                }
                return;
            }
            if matches!(base, Ty::BTreeMap(_, _) | Ty::HashMap(_, _)) {
                let map_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.lower_expr(rhs);
                self.emit(Inst::MapSetAt {
                    map_ty,
                    source: lhs.span.clone(),
                });
                return;
            }
            if matches!(base, Ty::Array { .. }) {
                let array_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.lower_expr(rhs);
                self.emit(Inst::SetArrayElemAt {
                    ty: array_ty,
                    source: lhs.span.clone(),
                });
                // SetArrayElemAt yields the updated array; store back into the place.
                self.store_place_after_array_set(receiver, &rt);
                return;
            }
        }
        if let Some(o) = op {
            // `*map.entry(k).or_insert(d) <op>= v`: read-modify-write through the map.
            if let ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } = &lhs.kind
            {
                if let Some(Callee::Builtin(BuiltinMethod::EntryOrInsert)) =
                    self.call_target(&inner.span)
                {
                    self.lower_entry_compound_assign(inner, op.expect("compound op"), rhs);
                    return;
                }
            }
            // Compound assignment through a place pointer.
            let lt = self.expr_ty(lhs);
            self.lower_place_ptr(lhs);
            let place_ptr_ty3 = self.slot_ptr_tyids_of_place(lhs);
            let slot = self.new_raw_slot(place_ptr_ty3);
            let _ = slot;
            self.emit(Inst::StoreLocal(slot));
            self.emit(Inst::LoadLocal(slot));
            let ptr_ty = self.ptr_ty_id(&lt);
            self.emit(Inst::LoadPtrAt {
                ptr_ty,
                volatile: false,
                atomic: false,
                source: lhs.span.clone(),
            });
            self.lower_expr(rhs);
            let rt = self.expr_ty(rhs);
            let numeric = |t: &Ty| t.is_numeric() || matches!(t, Ty::Bool | Ty::Char);
            if numeric(&rt) && numeric(&lt) {
                self.emit_cast(&rt, &lt);
            }
            self.emit_numeric_op_rev(o, &lt, &lhs.span, usize::MAX);
            let new_val_tmp = self.new_raw_slot(ptr_ty);
            let _ = new_val_tmp;
            let front_lt = lt.clone();
            let val_tid = self.ty_id(&front_lt);
            let tmp = self.new_raw_slot(val_tid);
            self.emit(Inst::StoreLocal(tmp));
            self.emit(Inst::LoadLocal(slot));
            self.emit(Inst::LoadLocal(tmp));
            self.emit(Inst::StorePtrAt {
                ptr_ty,
                volatile: false,
                atomic: false,
                source: lhs.span.clone(),
            });
            self.mark_reinit(lhs);
            return;
        }
        // Simple assignment.
        self.lower_expr(rhs);
        self.apply_coercion(&rhs.span);
        self.store_into_place(lhs);
        self.mark_reinit(lhs);
    }

    fn slot_ptr_tyids_of_place(&mut self, lhs: &Expr) -> TypeId {
        let lt = self.expr_ty(lhs);
        self.ptr_ty_id(&lt)
    }

    /// Emits `acc <op>= rhs` where stack is [old_value, rhs_value].
    fn emit_numeric_op_rev(&mut self, op: BinOp, ty: &Ty, span: &SourceSpan, _tmp: usize) {
        self.emit_numeric_op(op, ty, span);
    }

    fn store_place_after_array_set(&mut self, receiver: &Expr, _rt: &Ty) {
        // Array values are stored in the receiver's cell.
        match &receiver.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    self.store_slot(slot);
                    return;
                }
                self.emit(Inst::Drop);
            }
            _ => {
                self.emit(Inst::Drop);
            }
        }
    }
}
