use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_map(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::MapNew(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapMake { map_ty });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                // read path: map[key] (lvalue context handled by lower_stl_store)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                // MapGetAt pushes (value, ok)
                fb.emit(InstructionV2::MapGetAt {
                    map_ty,
                    source: self.sp(),
                });
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                fb.emit(InstructionV2::StoreLocal(ok_slot));
            }
            StlCallOp::MapAt(k, v) | StlCallOp::MapContains(k, v) | StlCallOp::MapCount(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapGetAt {
                    map_ty,
                    source: self.sp(),
                });
                if matches!(op, StlCallOp::MapAt(..)) {
                    let ok_slot = fb.alloc_local(self.table.bool_id());
                    fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                    fb.emit(InstructionV2::StoreLocal(ok_slot));
                } else {
                    // (value, ok) -> discard value, keep ok
                    let v_slot = fb.alloc_local(self.ty(v));
                    let _ = v_slot;
                    let vt2 = self.ty(v);
                    let tmp = fb.alloc_local(vt2);
                    fb.emit(InstructionV2::Local(tmp, vt2));
                    // Stack: [value, ok]; we want ok on top -> swap via store
                    // Currently stack: [value, ok]. Store ok in tmp2, then pop value.
                    let ok_tmp = fb.alloc_local(self.table.bool_id());
                    fb.emit(InstructionV2::Local(ok_tmp, self.table.bool_id()));
                    fb.emit(InstructionV2::StoreLocal(ok_tmp));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    fb.emit(InstructionV2::LoadLocal(ok_tmp));
                }
            }
            StlCallOp::MapInsert(k, v) | StlCallOp::MapEmplace(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapErase(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapDeleteAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapSize(k, v) | StlCallOp::MapEmpty(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapLen(map_ty));
                if matches!(op, StlCallOp::MapEmpty(..)) {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i64t,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::MapClear(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapMake { map_ty });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::MapFind(k, v) => {
                // Materialize entries, return iterator or end()
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let _ = (k, v);
                fb.emit(InstructionV2::ConstUnit);
            }
            StlCallOp::MapBegin(k, v) | StlCallOp::MapEnd(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
                let pair_ty = self.class_ty(&pair_cn);
                let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
                let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
                let _ = pair_ty;
                let _ = (keys_slice, vals_slice);
                // MapEntriesAt pushes keys slice, vals slice — but we want a slice of PAIRS.
                // Instead: build the pair-slice from entries. For iteration we use
                // an iterator struct { pairs: Slice<Pair>, i }.
                // Simpler: iterate by index over the map entries via MapEntriesAt once.
                fb.emit(InstructionV2::MapEntriesAt {
                    map_ty,
                    keys_slice_ty: keys_slice,
                    vals_slice_ty: vals_slice,
                    source: self.sp(),
                });
                // Stack: [keys, vals]. Zip into pairs at index time (in IterDeref).
                let vals_slot = fb.alloc_local(vals_slice);
                fb.emit(InstructionV2::Local(vals_slot, vals_slice));
                fb.emit(InstructionV2::StoreLocal(vals_slot));
                let keys_slot = fb.alloc_local(keys_slice);
                fb.emit(InstructionV2::Local(keys_slot, keys_slice));
                fb.emit(InstructionV2::StoreLocal(keys_slot));
                let i64t = self.table.i64_id();
                if matches!(op, StlCallOp::MapEnd(..)) {
                    fb.emit(InstructionV2::LoadLocal(keys_slot));
                    fb.emit(InstructionV2::SliceLen(keys_slice));
                } else {
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                }
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_map_iter_value(fb, k, v, keys_slot, vals_slot, i_slot);
            }
            _ => unreachable!("map STL operations are dispatched from lower_stl_op"),
        }
    }
}
