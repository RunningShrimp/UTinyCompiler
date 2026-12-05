use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Iterators
    // ------------------------------------------------------------------

    /// Materializes a slice/vec iterator closure from the slice VALUE on the stack.
    pub(super) fn make_slice_iterator(&mut self, slice_front: &Ty, span: &SourceSpan) {
        let base = peel_ty(slice_front);
        let elem = match &base {
            Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
            _ => Ty::Infer,
        };
        let slice_ty = self.ty_id(&base);
        let elem_ty = self.ty_id(&elem);
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self.cx.make_struct_type(
            &format!("__iterenv_slice{}", elem_ty.0),
            &[slice_ty, i64_ty, elem_ty],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Stack currently has the slice value.
        let slice_slot = self.new_raw_slot(slice_ty);
        self.emit(Inst::StoreLocal(slice_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(slice_slot));
        self.const_i64(0);
        self.emit_zero_value(&elem);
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
        let fidx = self.slice_next_fn(&base, &elem, env_ty, env_ptr_ty);
        let item_front = Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(elem.clone()),
        };
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(item_front),
            kind: super::super::types::IterKind::SliceRef,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }

    /// Builds (with caching) the `next` fn for a slice iterator with env {slice, idx, elem}.
    fn slice_next_fn(&mut self, base: &Ty, elem: &Ty, env_ty: TypeId, env_ptr_ty: TypeId) -> usize {
        let elem_ty = self.ty_id(elem);
        let key = format!("slice_next_{}", elem_ty.0);
        if let Some(&idx) = self.cx.iter_fns.get(&key) {
            return idx;
        }
        let slice_ty = self.ty_id(base);
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let elem_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: elem_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(elem.clone()),
        })));
        let sp = dummy_span();
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        // Entry: idx < len ?
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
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
        ib.emit(Inst::SliceLen(slice_ty));
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        // Yield: elem = slice[idx]; idx += 1; Some(&env.elem)
        ib.set_block(yield_b);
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
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 1,
        });
        ib.emit(Inst::SliceGetAt {
            slice_ty,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, elem_ty, elem_ptr);
        // idx += 1
        ib.emit(Inst::LoadLocal(0));
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::ProjectField {
            ty: env_ty,
            field_idx: 1,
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
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        // Some(&env.elem)
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, elem_ptr);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        // Done: None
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
