use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn str_split_next_fn(
        &mut self,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let key = "str_split_next".to_owned();
        if let Some(&idx) = self.cx.iter_fns.get(key.as_str()) {
            return idx;
        }
        let sp = span.clone();
        let vec_front = Ty::Vec(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Str),
        }));
        let slice_ty = self.ty_id(&vec_front);
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let opt_ty = self.ty_id(&Ty::Option(Box::new(Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Str),
        })));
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
        ib.emit(Inst::SliceLen(slice_ty));
        ib.emit(Inst::CompareAt {
            ty: i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        let yield_b = ib.new_block();
        let done_b = ib.new_block();
        ib.branch(yield_b, done_b);
        ib.set_block(yield_b);
        // part = parts[idx] (a String value); idx += 1; Some(part)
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
        ib.emit(Inst::SliceGetAt {
            slice_ty,
            source: sp.clone(),
        });
        let part_slot = ib.new_raw_local(self, self.cx.table.string_id());
        ib.emit(Inst::StoreLocal(part_slot));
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
        ib.emit(Inst::LoadLocal(part_slot));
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
        self.cx.iter_fns.insert(key.to_owned(), idx);
        idx
    }

    /// str::parse::<T>() -> Result<T, String>.
    pub(super) fn lower_str_parse(&mut self, ty: &Ty, span: &SourceSpan) {
        // Stack: the string value.
        let target = match ty {
            Ty::Result(t, _) => (**t).clone(),
            _ => Ty::Infer,
        };
        let target = target.resolve_defaults();
        let s_slot = self.new_cell_slot(&Ty::String);
        self.alloc_cell(s_slot);
        self.store_slot(s_slot);
        let is_float = target.is_float();
        if is_float {
            self.load_slot(s_slot);
            self.emit(Inst::BuiltinAt {
                op: StdlibBuiltinOp::ParseF64,
                aux_ty: None,
                source: span.clone(),
            });
        } else {
            self.load_slot(s_slot);
            self.emit(Inst::BuiltinAt {
                op: StdlibBuiltinOp::ParseI64,
                aux_ty: None,
                source: span.clone(),
            });
        }
        // Stack: [value, ok]
        let ok_slot = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(ok_slot);
        self.store_slot(ok_slot);
        let val_slot = self.new_cell_slot(&if is_float {
            Ty::Float(super::super::types::FloatKind::F64)
        } else {
            Ty::Int(super::super::types::IntKind::I64)
        });
        self.alloc_cell(val_slot);
        self.store_slot(val_slot);
        self.load_slot(ok_slot);
        let res_ty = self.ty_id(ty);
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        let ok_b = self.new_block();
        let err_b = self.new_block();
        let end_b = self.new_block();
        self.branch(ok_b, err_b);
        self.set_block(ok_b);
        self.load_slot(val_slot);
        self.emit_cast(
            &if is_float {
                Ty::Float(super::super::types::FloatKind::F64)
            } else {
                Ty::Int(super::super::types::IntKind::I64)
            },
            &target,
        );
        self.emit(Inst::MakeTaggedEnum {
            ty: res_ty,
            variant_idx: 0,
        });
        self.store_slot(result);
        self.jump(end_b);
        self.set_block(err_b);
        self.const_string("invalid digit found in string");
        self.emit(Inst::MakeTaggedEnum {
            ty: res_ty,
            variant_idx: 1,
        });
        self.store_slot(result);
        self.jump(end_b);
        self.set_block(end_b);
        self.load_slot(result);
    }
}
