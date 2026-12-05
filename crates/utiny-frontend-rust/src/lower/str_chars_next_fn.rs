use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn str_chars_next_fn(
        &mut self,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let key = "str_chars_next".to_owned();
        if let Some(&idx) = self.cx.iter_fns.get(key.as_str()) {
            return idx;
        }
        let sp = span.clone();
        let _string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Char)));
        let u32_ty = self.cx.table.u32_id();
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
        // (cp, width) = Utf8DecodeChar(s, idx); width == 0 -> None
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
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::BuiltinAt {
            op: StdlibBuiltinOp::Utf8DecodeChar,
            aux_ty: None,
            source: sp.clone(),
        });
        // Stack: [cp u32, width i64]
        let width_slot = ib.new_raw_local(self, i64_ty);
        ib.emit(Inst::StoreLocal(width_slot));
        let cp_slot = ib.new_raw_local(self, u32_ty);
        ib.emit(Inst::StoreLocal(cp_slot));
        ib.emit(Inst::LoadLocal(width_slot));
        ib.emit(Inst::ConstInt {
            ty: i64_ty,
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let done_b = ib.new_block();
        let yield_b = ib.new_block();
        ib.branch(done_b, yield_b);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        ib.set_block(yield_b);
        // idx += width
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(width_slot));
        ib.emit(Inst::IntOpAt {
            ty: i64_ty,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        // Some(cp as char(i32))
        ib.emit(Inst::LoadLocal(cp_slot));
        ib.emit(Inst::CastAt {
            from: u32_ty,
            to: self.cx.table.i32_id(),
            mode: CastMode::IntToInt,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key.to_owned(), idx);
        idx
    }

    /// str.split(delim) iterator: eagerly splits via the prelude, then iterates parts.
    pub(super) fn make_str_split_iterator(&mut self, span: &SourceSpan) {
        // Stack: [s, delim] — call prelude __std_str_split(s, delim) -> Vec<&str>.
        let split_fn = self
            .prog
            .modules
            .get(&vec![super::super::sema::PRELUDE_MOD[0].to_owned()])
            .and_then(|m| m.fns.get("__std_str_split").copied())
            .expect("prelude split fn");
        let fidx = self.cx.fn_index_for(self.prog, split_fn, &[]);
        // Stack is [s, delim] already in argument order.
        self.emit(Inst::CallDirect { function: fidx });
        // Now iterate the Vec<String> by value (item = &str = String).
        let vec_front = Ty::Vec(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Str),
        }));
        let slice_ty = self.ty_id(&vec_front);
        let string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self
            .cx
            .make_struct_type("__iterenv_strsplit", &[slice_ty, i64_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let parts_slot = self.new_raw_slot(slice_ty);
        self.emit(Inst::StoreLocal(parts_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(parts_slot));
        self.const_i64(0);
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
        let fidx2 = self.str_split_next_fn(env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(Ty::Str),
            }),
            kind: super::super::types::IterKind::StrSplit,
        });
        let _ = string_ty;
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx2,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}
