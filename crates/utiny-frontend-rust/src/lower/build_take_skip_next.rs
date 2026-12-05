use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// take/skip: env { inner, remaining }
    pub(super) fn build_take_skip_next(
        &mut self,
        is_take: bool,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let mut ib = IterBuilder::new(env_ptr_ty, opt);
        if is_take {
            // if remaining > 0 { remaining -= 1; inner() } else { None }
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
                bits: 0,
            });
            ib.emit(Inst::CompareAt {
                ty: i64_ty,
                op: CompareOpV2::Gt,
                source: sp.clone(),
            });
            let go = ib.new_block();
            let stop = ib.new_block();
            ib.branch(go, stop);
            ib.set_block(go);
            // remaining -= 1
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
                op: IntOp::Sub,
                overflow: utiny_ir::v2::OverflowMode::Wrapping,
                source: sp.clone(),
            });
            ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
            // inner()
            ib.load_env_field(env_ptr_ty, env_ty, 0);
            ib.emit(Inst::CallIndirectAt {
                func_ty: inner_func_ty,
                source: sp.clone(),
            });
            ib.ret(1);
            ib.set_block(stop);
            ib.emit(Inst::MakeTaggedEnum {
                ty: opt,
                variant_idx: 1,
            });
            ib.ret(1);
        } else {
            // skip: loop discarding while remaining > 0, then inner().
            let loop_b = ib.new_block();
            let done_skip = ib.new_block();
            ib.jump(loop_b);
            ib.set_block(loop_b);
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
                bits: 0,
            });
            ib.emit(Inst::CompareAt {
                ty: i64_ty,
                op: CompareOpV2::Gt,
                source: sp.clone(),
            });
            let dec_b = ib.new_block();
            ib.branch(dec_b, done_skip);
            ib.set_block(dec_b);
            // remaining -= 1; discard inner()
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
                op: IntOp::Sub,
                overflow: utiny_ir::v2::OverflowMode::Wrapping,
                source: sp.clone(),
            });
            ib.store_env_field(self, env_ptr_ty, env_ty, 1, i64_ty, i64_ptr);
            ib.load_env_field(env_ptr_ty, env_ty, 0);
            ib.emit(Inst::CallIndirectAt {
                func_ty: inner_func_ty,
                source: sp.clone(),
            });
            ib.emit(Inst::Drop);
            ib.jump(loop_b);
            ib.set_block(done_skip);
            ib.load_env_field(env_ptr_ty, env_ty, 0);
            ib.emit(Inst::CallIndirectAt {
                func_ty: inner_func_ty,
                source: sp.clone(),
            });
            ib.ret(1);
        }
        let a = self.ty_id(item).0;
        ib.finish(
            self,
            format!("__iter_{}_{}", if is_take { "take" } else { "skip" }, a),
        )
    }

    /// enumerate: env { inner, i, elem }
    pub(super) fn build_enumerate_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let i64_ty = self.cx.table.i64_id();
        let i64_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: i64_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let item_id = self.ty_id(item);
        let item_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: item_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Out item = (usize, Item) tuple struct.
        let tuple_ty = self.ty_id(&Ty::Tuple(vec![
            Ty::Int(super::super::types::IntKind::Usize),
            item.clone(),
        ]));
        let out_opt = self.ty_id(&Ty::Option(Box::new(Ty::Tuple(vec![
            Ty::Int(super::super::types::IntKind::Usize),
            item.clone(),
        ]))));
        let in_opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let scrut = ib.new_raw_local(self, in_opt);
        ib.emit(Inst::StoreLocal(scrut));
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumTag { ty: in_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let some_b = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(some_b, none_b);
        ib.set_block(some_b);
        // elem = payload
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: in_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, item_id, item_ptr);
        // (i, elem); i += 1
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 1, i64_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        // usize cast: i64 -> u64
        ib.emit(Inst::CastAt {
            from: i64_ty,
            to: self.cx.table.u64_id(),
            mode: CastMode::IntToInt,
            source: sp.clone(),
        });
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
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, item_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: item_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeStruct { ty: tuple_ty });
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: out_opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let a = self.ty_id(item).0;
        ib.finish(self, format!("__iter_enumerate_{a}"))
    }
}
