use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Pushes the ADDRESS of the receiver's mutation target, dereferencing `&mut`
    /// receivers (e.g. `out: &mut String` parameters).
    pub(super) fn place_ptr_of_receiver(&mut self, expr: &Expr) {
        let recv_ty = self.expr_ty(expr);
        if matches!(recv_ty, Ty::Ref { .. }) {
            // The receiver is already a mutable reference to the target.
            self.lower_expr(expr);
        } else {
            self.lower_place_ptr(expr);
        }
    }

    pub(super) fn slot_of_place(&mut self, expr: &Expr) -> usize {
        if let ExprKind::Path { segments } = &expr.kind {
            if segments.len() == 1 {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    return slot;
                }
            }
        }
        // Materialize the receiver into a temp cell.
        let ty = self.expr_ty(expr);
        let slot = self.new_cell_slot(&ty);
        self.alloc_cell(slot);
        self.lower_expr(expr);
        self.store_slot(slot);
        slot
    }

    /// `*map.entry(k).or_insert(d) <op>= v`: get-or-insert, apply the operator, store back.
    pub(super) fn lower_entry_compound_assign(
        &mut self,
        or_insert_call: &Expr,
        op: BinOp,
        rhs: &Expr,
    ) {
        let ExprKind::MethodCall {
            receiver: entry_expr,
            args: oi_args,
            ..
        } = &or_insert_call.kind
        else {
            return;
        };
        let Some(default) = oi_args.first() else {
            return;
        };
        // Evaluate the `map.entry(k)` expression to the {map, key} struct.
        let entry_ty = self.expr_ty(entry_expr);
        let entry_struct_ty = self.ty_id(&entry_ty);
        let (map_front, key_front, val_front) = match &entry_ty {
            Ty::MapEntry { is_btree, key, val } => {
                let m = if *is_btree {
                    Ty::BTreeMap(key.clone(), val.clone())
                } else {
                    Ty::HashMap(key.clone(), val.clone())
                };
                (m, (**key).clone(), (**val).clone())
            }
            _ => return,
        };
        let map_ty = self.ty_id(&map_front);
        let entry_slot = self.new_cell_slot(&entry_ty);
        self.alloc_cell(entry_slot);
        self.lower_expr(entry_expr);
        self.store_slot(entry_slot);
        // map = entry._0, key = entry._1
        let entry_map_slot = self.new_cell_slot(&map_front);
        self.alloc_cell(entry_map_slot);
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 0,
        });
        self.store_slot(entry_map_slot);
        let entry_key_slot = self.new_cell_slot(&key_front);
        self.alloc_cell(entry_key_slot);
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 1,
        });
        self.store_slot(entry_key_slot);
        // cur, found = MapGetAt(map, key); if !found { cur = default; MapSetAt(map, key, cur) }
        let cur_slot = self.new_cell_slot(&val_front);
        self.alloc_cell(cur_slot);
        let found_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(found_slot);
        self.load_slot(entry_map_slot);
        self.load_slot(entry_key_slot);
        self.emit(Inst::MapGetAt {
            map_ty,
            source: or_insert_call.span.clone(),
        });
        self.store_slot(found_slot);
        self.store_slot(cur_slot);
        self.load_slot(found_slot);
        let present_b = self.new_block();
        let insert_b = self.new_block();
        let join_b = self.new_block();
        self.branch(present_b, insert_b);
        self.set_block(insert_b);
        self.lower_expr(default);
        self.store_slot(cur_slot);
        self.load_slot(entry_map_slot);
        self.load_slot(entry_key_slot);
        self.load_slot(cur_slot);
        self.emit(Inst::MapSetAt {
            map_ty,
            source: or_insert_call.span.clone(),
        });
        self.jump(join_b);
        self.set_block(present_b);
        self.jump(join_b);
        // new = cur <op> rhs
        self.set_block(join_b);
        self.load_slot(cur_slot);
        self.lower_expr(rhs);
        self.emit_numeric_op(op, &val_front, &or_insert_call.span);
        let new_slot = self.new_cell_slot(&val_front);
        self.alloc_cell(new_slot);
        self.store_slot(new_slot);
        self.load_slot(entry_map_slot);
        self.load_slot(entry_key_slot);
        self.load_slot(new_slot);
        self.emit(Inst::MapSetAt {
            map_ty,
            source: or_insert_call.span.clone(),
        });
    }

    /// Dereferences a `&K` key expression when the map key type `k` is a value type.
    pub(super) fn lower_map_key(&mut self, key: &Expr, k: &Ty) {
        let key_ty = self.expr_ty(key);
        self.lower_expr(key);
        match (&key_ty, k) {
            (Ty::Ref { inner, .. }, _)
                if inner.as_ref().strip_lifetimes() == k.strip_lifetimes() =>
            {
                let ptr_ty = self.ptr_ty_id(inner);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: key.span.clone(),
                });
            }
            _ => {}
        }
    }

    pub(super) fn lower_map_get(&mut self, recv: &Expr, key: &Expr, ty: &Ty, span: &SourceSpan) {
        let recv_ty = self.expr_ty(recv);
        let base = peel_ty(&recv_ty);
        let map_ty = self.ty_id(&base);
        let (k, val) = match &base {
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => ((**k).clone(), (**v).clone()),
            _ => (Ty::Infer, Ty::Infer),
        };
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        self.emit_zero_value(ty);
        self.store_slot(result);
        self.lower_expr(recv);
        // `m.get(..)` on `m: &Map` auto-derefs to the map value.
        if matches!(&recv_ty, Ty::Ref { .. }) {
            let ref_tid = self.ty_id(&recv_ty);
            self.emit(Inst::LoadPtrAt {
                ptr_ty: ref_tid,
                volatile: false,
                atomic: false,
                source: span.clone(),
            });
        }
        self.lower_map_key(key, &k);
        self.emit(Inst::MapGetAt {
            map_ty,
            source: span.clone(),
        });
        // Stack: [value, found]
        let found_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(found_slot);
        self.store_slot(found_slot);
        let val_slot = self.new_cell_slot(&val);
        self.alloc_cell(val_slot);
        self.store_slot(val_slot);
        self.load_slot(found_slot);
        let ok_block = self.new_block();
        let end_block = self.new_block();
        self.branch(ok_block, end_block);
        self.set_block(ok_block);
        // Wrap the temp value cell's address in Some.
        self.addr_of(val_slot);
        let opt_ty = self.ty_id(ty);
        self.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        self.store_slot(result);
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }

    pub(super) fn lower_entry_or_insert(
        &mut self,
        recv: &Expr,
        default: &Expr,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        // recv evaluates to the entry struct {map, key}.
        let recv_ty = self.expr_ty(recv);
        let (k, v, base_map) = match &recv_ty {
            Ty::MapEntry { key, val, .. } => {
                let bm = Ty::BTreeMap(key.clone(), val.clone());
                ((**key).clone(), (**val).clone(), bm)
            }
            _ => (Ty::Infer, Ty::Infer, Ty::Infer),
        };
        let _ = (k, base_map);
        let map_ty = self.ty_id(&peel_ty(&recv_ty));
        let _ = map_ty;
        // Evaluate: temp value cell = get-or-insert; result = address of cell.
        let result_cell = self.new_cell_slot(&v);
        self.alloc_cell(result_cell);
        // recv is the entry struct value {map, key}.
        let entry_slot = self.new_cell_slot(&recv_ty);
        self.alloc_cell(entry_slot);
        self.lower_expr(recv);
        self.store_slot(entry_slot);
        // map_get
        self.load_slot(entry_slot);
        let entry_struct_ty = self.ty_id(&recv_ty);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 0,
        });
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 1,
        });
        let recv_map_ty = match &recv_ty {
            Ty::MapEntry { is_btree, key, val } => {
                if *is_btree {
                    self.ty_id(&Ty::BTreeMap(key.clone(), val.clone()))
                } else {
                    self.ty_id(&Ty::HashMap(key.clone(), val.clone()))
                }
            }
            _ => self.ty_id(&Ty::Infer),
        };
        self.emit(Inst::MapGetAt {
            map_ty: recv_map_ty,
            source: span.clone(),
        });
        let found_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(found_slot);
        self.store_slot(found_slot);
        self.store_slot(result_cell);
        self.load_slot(found_slot);
        let insert_block = self.new_block();
        let end_block = self.new_block();
        self.branch(end_block, insert_block);
        self.set_block(insert_block);
        // Insert default and store into result cell.
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 0,
        });
        self.load_slot(entry_slot);
        self.emit(Inst::ProjectField {
            ty: entry_struct_ty,
            field_idx: 1,
        });
        self.lower_expr(default);
        self.store_slot(result_cell);
        self.load_slot(result_cell);
        self.emit(Inst::MapSetAt {
            map_ty: recv_map_ty,
            source: span.clone(),
        });
        self.jump(end_block);
        self.set_block(end_block);
        self.addr_of(result_cell);
        let _ = ty;
    }
}
