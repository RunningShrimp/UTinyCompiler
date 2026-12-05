use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Map & string iterators, str parse
    // ------------------------------------------------------------------

    /// Materializes a map iterator from the map VALUE on the stack (entries snapshot).
    pub(super) fn make_map_iterator(
        &mut self,
        map_front: &Ty,
        keys_only: bool,
        vals_only: bool,
        span: &SourceSpan,
    ) {
        let base = peel_ty(map_front);
        let (k, v) = match &base {
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => ((**k).clone(), (**v).clone()),
            _ => (Ty::Infer, Ty::Infer),
        };
        let map_ty = self.ty_id(&base);
        let k_id = self.ty_id(&k);
        let v_id = self.ty_id(&v);
        let i64_id = self.cx.table.i64_id();
        let keys_slice_ty = self.ty_id(&Ty::Vec(Box::new(k.clone())));
        let vals_slice_ty = self.ty_id(&Ty::Vec(Box::new(v.clone())));
        // MapEntriesAt pops the map and pushes (keys_slice, vals_slice).
        let vals_slot = self.new_raw_slot(vals_slice_ty);
        let keys_slot = self.new_raw_slot(keys_slice_ty);
        self.emit(Inst::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(vals_slot));
        self.emit(Inst::StoreLocal(keys_slot));
        // env { keys, vals, idx, ek, ev }
        let env_ty = self.cx.make_struct_type(
            &format!("__iterenv_map{}_{}", k_id.0, v_id.0),
            &[keys_slice_ty, vals_slice_ty, i64_id, k_id, v_id],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(keys_slot));
        self.emit(Inst::LoadLocal(vals_slot));
        self.const_i64(0);
        self.emit_zero_value(&k);
        self.emit_zero_value(&v);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: span.clone(),
        });
        let fidx = self.map_next_fn(&k, &v, env_ty, env_ptr_ty, span);
        let item_front = if keys_only {
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(k.clone()),
            }
        } else if vals_only {
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(v.clone()),
            }
        } else {
            Ty::Tuple(vec![
                Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(k),
                },
                Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(v),
                },
            ])
        };
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(item_front),
            kind: super::super::types::IterKind::MapEntries,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }

    fn map_next_fn(
        &mut self,
        k: &Ty,
        v: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let k_id = self.ty_id(k);
        let v_id = self.ty_id(v);
        let key = format!("map_next_{}_{}", k_id.0, v_id.0);
        if let Some(&idx) = self.cx.iter_fns.get(&key) {
            return idx;
        }
        let sp = span.clone();
        let keys_slice_ty = self.ty_id(&Ty::Vec(Box::new(k.clone())));
        let vals_slice_ty = self.ty_id(&Ty::Vec(Box::new(v.clone())));
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let k_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: k_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let v_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: v_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let tuple_front = Ty::Tuple(vec![
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(k.clone()),
            },
            Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(v.clone()),
            },
        ]);
        let tuple_ty = self.ty_id(&tuple_front);
        let opt_ty = self.ty_id(&Ty::Option(Box::new(tuple_front)));
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        // idx < keys.len() ?
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 0,
        });
        ib.emit(Inst::SliceLen(keys_slice_ty));
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        ib.set_block(yield_b);
        // ek = keys[idx]; ev = vals[idx]
        for (field, slice_ty, ptr_ty) in [
            (3usize, keys_slice_ty, k_ptr),
            (4usize, vals_slice_ty, v_ptr),
        ] {
            let src_field = if field == 3 { 0usize } else { 1usize };
            ib.emit(Inst::LoadLocal(0));
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: env_ptr_ty,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::ProjectField {
                ty: env_ty,
                field_idx: src_field,
            });
            ib.emit(Inst::LoadLocal(0));
            ib.field_ptr(env_ptr_ty, env_ty, 2, i64_ptr);
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
            ib.emit(Inst::SliceGetAt {
                slice_ty,
                source: sp.clone(),
            });
            let elem_ty = if field == 3 { k_id } else { v_id };
            ib.store_env_field(self, env_ptr_ty, env_ty, field, elem_ty, ptr_ty);
        }
        // idx += 1
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 1,
        });
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, i64_ty, i64_ptr);
        // Some((&ek, &ev))
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 3, k_ptr);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 4, v_ptr);
        ib.emit(Inst::MakeStruct { ty: tuple_ty });
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key, idx);
        idx
    }
}
