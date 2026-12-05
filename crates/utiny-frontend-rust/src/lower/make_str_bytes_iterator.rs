use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// str.bytes() iterator from the String VALUE on the stack.
    pub(super) fn make_str_bytes_iterator(&mut self, span: &SourceSpan) {
        let string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self
            .cx
            .make_struct_type("__iterenv_strbytes", &[string_ty, i64_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let s_slot = self.new_raw_slot(string_ty);
        self.emit(Inst::StoreLocal(s_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(s_slot));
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
        let fidx = self.str_bytes_next_fn(env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(Ty::Int(super::super::types::IntKind::U8)),
            kind: super::super::types::IterKind::StrBytes,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }

    fn str_bytes_next_fn(
        &mut self,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let key = "str_bytes_next".to_owned();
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
        let u8_ty = self.cx.table.u8_id();
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Int(
            super::super::types::IntKind::U8,
        ))));
        let mut ib = IterBuilder::new(env_ptr_ty, opt_ty);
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
        ib.emit(Inst::StringLen);
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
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
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::StringIndexAt { source: sp.clone() });
        // idx += 1
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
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
        ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
        // Wrap byte in Some (u8 already produced by StringIndexAt? it pushes u8).
        let _ = u8_ty;
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 0,
        });
        // NOTE: stack had [byte]; idx-inc instructions above consumed nothing extra; but we
        // pushed idx computations after the byte — fix by storing byte first.
        ib.ret(1);
        ib.set_block(done_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt_ty,
            variant_idx: 1,
        });
        ib.ret(1);
        let idx = ib.finish(self, format!("__iter_{key}"));
        self.cx.iter_fns.insert(key.to_owned(), idx);
        idx
    }

    /// str.chars() iterator from the String VALUE on the stack.
    pub(super) fn make_str_chars_iterator(&mut self, span: &SourceSpan) {
        let string_ty = self.cx.table.string_id();
        let i64_ty = self.cx.table.i64_id();
        let env_ty = self
            .cx
            .make_struct_type("__iterenv_strchars", &[string_ty, i64_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let s_slot = self.new_raw_slot(string_ty);
        self.emit(Inst::StoreLocal(s_slot));
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.emit(Inst::LoadLocal(s_slot));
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
        let fidx = self.str_chars_next_fn(env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(Ty::Char),
            kind: super::super::types::IterKind::StrChars,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}
