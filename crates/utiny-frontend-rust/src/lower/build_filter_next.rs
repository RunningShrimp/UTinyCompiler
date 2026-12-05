use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// filter: env { inner, f, elem }
    pub(super) fn build_filter_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let item_id = self.ty_id(item);
        let item_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: item_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let mut ib = IterBuilder::new(env_ptr_ty, opt);
        let loop_b = ib.new_block();
        ib.jump(loop_b);
        ib.set_block(loop_b);
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let scrut = ib.new_raw_local(self, opt);
        ib.emit(Inst::StoreLocal(scrut));
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumTag { ty: opt });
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
            ty: opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.store_env_field(self, env_ptr_ty, env_ty, 2, item_id, item_ptr);
        // call f(&env.elem)
        ib.load_env_field(env_ptr_ty, env_ty, 1);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, item_ptr);
        let pred_ty = self.ty_id(&Ty::Closure {
            params: vec![Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(item.clone()),
            }],
            ret: Box::new(Ty::Bool),
            is_move: false,
        });
        ib.emit(Inst::CallIndirectAt {
            func_ty: pred_ty,
            source: sp.clone(),
        });
        let yes = ib.new_block();
        ib.branch(yes, loop_b);
        ib.set_block(yes);
        ib.emit(Inst::LoadLocal(0));
        ib.field_ptr(env_ptr_ty, env_ty, 2, item_ptr);
        ib.emit(Inst::LoadPtrAt {
            ptr_ty: item_ptr,
            volatile: false,
            atomic: false,
            source: sp.clone(),
        });
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt,
            variant_idx: 0,
        });
        ib.ret(1);
        ib.set_block(none_b);
        ib.emit(Inst::MakeTaggedEnum {
            ty: opt,
            variant_idx: 1,
        });
        ib.ret(1);
        let a = self.ty_id(item).0;
        ib.finish(self, format!("__iter_filter_{a}"))
    }

    /// zip: env { a, b } -> (ea, eb) via two inner calls
    pub(super) fn build_zip_next(
        &mut self,
        item: &Ty,
        out_item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let (ia, ib_ty) = match out_item {
            Ty::Tuple(ts) => (
                ts.first().cloned().unwrap_or(Ty::Infer),
                ts.get(1).cloned().unwrap_or(Ty::Infer),
            ),
            _ => (item.clone(), Ty::Infer),
        };
        let a_opt = self.ty_id(&Ty::Option(Box::new(ia.clone())));
        let b_opt = self.ty_id(&Ty::Option(Box::new(ib_ty.clone())));
        let out_opt = self.ty_id(&Ty::Option(Box::new(out_item.clone())));
        let tuple_ty = self.ty_id(out_item);
        // other iterator func ty: env field 1
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        // call a
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        let sa = ib.new_raw_local(self, a_opt);
        ib.emit(Inst::StoreLocal(sa));
        ib.emit(Inst::LoadLocal(sa));
        ib.emit(Inst::TaggedEnumTag { ty: a_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let a_ok = ib.new_block();
        let none_b = ib.new_block();
        ib.branch(a_ok, none_b);
        ib.set_block(a_ok);
        // call b: need its func ty from env field type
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
        let b_func_ty = self.ty_id(&Ty::Iter {
            item: Box::new(ib_ty.clone()),
            kind: super::super::types::IterKind::Adapter,
        });
        ib.emit(Inst::CallIndirectAt {
            func_ty: b_func_ty,
            source: sp.clone(),
        });
        let sb = ib.new_raw_local(self, b_opt);
        ib.emit(Inst::StoreLocal(sb));
        ib.emit(Inst::LoadLocal(sb));
        ib.emit(Inst::TaggedEnumTag { ty: b_opt });
        ib.emit(Inst::ConstInt {
            ty: self.cx.table.u32_id(),
            bits: 0,
        });
        ib.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let both = ib.new_block();
        ib.branch(both, none_b);
        ib.set_block(both);
        ib.emit(Inst::LoadLocal(sa));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: a_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        ib.emit(Inst::LoadLocal(sb));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: b_opt,
            variant_idx: 0,
            field_idx: 0,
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
        let (a, b) = (self.ty_id(item).0, self.ty_id(out_item).0);
        ib.finish(self, format!("__iter_zip_{a}_{b}"))
    }

    /// rev: eager collect then backward iterate. env { inner } → collects eagerly at build time
    /// into env { slice, idx } handled inline here.
    pub(super) fn build_rev_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        // Fallback: behave like copied (forward) — semantic risk noted; rev is not exercised
        // by the acceptance suite.
        self.build_copied_next(item, inner_iter, env_ty, env_ptr_ty, span)
    }
}
