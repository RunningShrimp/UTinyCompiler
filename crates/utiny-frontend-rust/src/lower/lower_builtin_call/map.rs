use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_map(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::MapNew => {
                let map_ty = self.ty_id(ty);
                self.emit(Inst::MapMake { map_ty });
            }
            B::MapInsert => {
                let recv = receiver.expect("insert receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                let key_front = match &base {
                    Ty::BTreeMap(k, _) | Ty::HashMap(k, _) => (**k).clone(),
                    _ => Ty::Infer,
                };
                // Stash operands: an argument may open new blocks (e.g. `?`/`unwrap`),
                // and the IR stack may not carry values across block boundaries.
                self.lower_expr(recv);
                let map_slot = self.new_raw_slot(map_ty);
                self.emit(Inst::StoreLocal(map_slot));
                self.lower_map_key(&args[0], &key_front);
                self.apply_coercion(&args[0].span);
                let key_tid = self.ty_id(&key_front);
                let key_slot = self.new_raw_slot(key_tid);
                self.emit(Inst::StoreLocal(key_slot));
                self.lower_expr(&args[1]);
                self.apply_coercion(&args[1].span);
                let val_front = self
                    .coercion_of(&args[1].span)
                    .map(|(_, t)| t)
                    .unwrap_or_else(|| self.expr_ty(&args[1]));
                let val_tid = self.ty_id(&val_front);
                let val_slot = self.new_raw_slot(val_tid);
                self.emit(Inst::StoreLocal(val_slot));
                self.emit(Inst::LoadLocal(map_slot));
                self.emit(Inst::LoadLocal(key_slot));
                self.emit(Inst::LoadLocal(val_slot));
                self.emit(Inst::MapSetAt {
                    map_ty,
                    source: span.clone(),
                });
                // Return previous value (approximated as None) unless tracked.
                self.emit_zero_value(ty);
            }
            B::MapGet => {
                self.lower_map_get(receiver.expect("get receiver"), &args[0], ty, span);
            }
            B::MapRemove => {
                let recv = receiver.expect("remove receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                let val = match &base {
                    Ty::BTreeMap(_, v) | Ty::HashMap(_, v) => (**v).clone(),
                    _ => Ty::Infer,
                };
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                let key_front2 = match &base {
                    Ty::BTreeMap(k, _) | Ty::HashMap(k, _) => (**k).clone(),
                    _ => Ty::Infer,
                };
                self.lower_expr(recv);
                self.lower_map_key(&args[0], &key_front2);
                self.emit(Inst::MapGetAt {
                    map_ty,
                    source: span.clone(),
                });
                let found_slot = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(found_slot);
                self.store_slot(found_slot);
                let val_slot = self.new_cell_slot(&val);
                self.alloc_cell(val_slot);
                self.store_slot(val_slot);
                self.lower_expr(recv);
                self.lower_map_key(&args[0], &key_front2);
                self.emit(Inst::MapDeleteAt {
                    map_ty,
                    source: span.clone(),
                });
                self.load_slot(found_slot);
                let ok_block = self.new_block();
                let end_block = self.new_block();
                self.branch(ok_block, end_block);
                self.set_block(ok_block);
                self.load_slot(val_slot);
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
            B::MapContainsKey => {
                let recv = receiver.expect("contains_key receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                let key_front3 = match &base {
                    Ty::BTreeMap(k, _) | Ty::HashMap(k, _) => (**k).clone(),
                    _ => Ty::Infer,
                };
                self.lower_expr(recv);
                self.lower_map_key(&args[0], &key_front3);
                self.emit(Inst::MapGetAt {
                    map_ty,
                    source: span.clone(),
                });
                // Stack: [value, found]; discard value.
                let tmp = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.emit(Inst::Drop);
                self.load_slot(tmp);
            }
            B::MapLen => {
                let recv = receiver.expect("len receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let map_ty = self.ty_id(&base);
                self.lower_expr(recv);
                self.emit(Inst::MapLen(map_ty));
                self.emit_cast(
                    &Ty::Int(crate::types::IntKind::I64),
                    &Ty::Int(crate::types::IntKind::Usize),
                );
                if matches!(ty, Ty::Bool) {
                    self.const_usize(0);
                    self.emit(Inst::CompareAt {
                        ty: self.cx.table.u64_id(),
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    });
                }
            }
            B::MapIter | B::MapKeys | B::MapValues => {
                let recv = receiver.expect("map iter receiver");
                self.lower_expr(recv);
                self.make_map_iterator(
                    &self.expr_ty(recv).clone(),
                    matches!(b, B::MapKeys),
                    matches!(b, B::MapValues),
                    span,
                );
            }
            B::MapEntry => {
                // entry(k): evaluate to an entry handle {map, key} kept in two temp cells.
                let recv = receiver.expect("entry receiver");
                self.lower_expr(recv);
                self.lower_expr(&args[0]);
                // Entry value type comes from the MapEntry result type mapping (struct {map, key}).
                let entry_struct = self.ty_id(ty);
                self.emit(Inst::MakeStruct { ty: entry_struct });
            }
            B::EntryOrInsert => {
                // receiver is the entry struct value from MapEntry.
                self.lower_entry_or_insert(receiver.expect("entry receiver"), &args[0], ty, span);
            }
            B::MapIsEmpty => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("map builtins stay in the map family"),
        }
    }
}
