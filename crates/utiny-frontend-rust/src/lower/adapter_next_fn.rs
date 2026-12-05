use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Builds the next fn for an adapter.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn adapter_next_fn(
        &mut self,
        b: &BuiltinMethod,
        item: &Ty,
        out_item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        use BuiltinMethod as B;
        let key = format!(
            "iter_next_{}_{}_{}",
            match b {
                B::IterMap => "map",
                B::IterFilter => "filter",
                B::IterFilterMap => "filter_map",
                B::IterCopied => "copied",
                B::IterTake => "take",
                B::IterSkip => "skip",
                B::IterRev => "rev",
                B::IterEnumerate => "enumerate",
                B::IterZip => "zip",
                _ => "x",
            },
            self.ty_id(item).0,
            self.ty_id(out_item).0
        );
        if let Some(&idx) = self.cx.iter_fns.get(&key) {
            return idx;
        }
        let idx = match b {
            B::IterMap => self.build_map_next(item, out_item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterCopied => self.build_copied_next(item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterTake | B::IterSkip => self.build_take_skip_next(
                matches!(b, B::IterTake),
                item,
                inner_iter,
                env_ty,
                env_ptr_ty,
                span,
            ),
            B::IterEnumerate => {
                self.build_enumerate_next(item, inner_iter, env_ty, env_ptr_ty, span)
            }
            B::IterFilter => self.build_filter_next(item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterZip => self.build_zip_next(item, out_item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterFilterMap => self.build_filter_next(item, inner_iter, env_ty, env_ptr_ty, span),
            B::IterRev => self.build_rev_next(item, inner_iter, env_ty, env_ptr_ty, span),
            _ => self.build_copied_next(item, inner_iter, env_ty, env_ptr_ty, span),
        };
        self.cx.iter_fns.insert(key, idx);
        idx
    }

    /// map: env { inner, f }; next = inner().map(f)
    fn build_map_next(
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
        let out_opt = self.ty_id(&Ty::Option(Box::new(out_item.clone())));
        let in_opt = self.ty_id(&Ty::Option(Box::new(item.clone())));
        let item_id = self.ty_id(item);
        let item_ptr = self.cx.table.intern(TypeKind::Pointer {
            target: item_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let mut ib = IterBuilder::new(env_ptr_ty, out_opt);
        // call inner
        ib.load_env_field(env_ptr_ty, env_ty, 0);
        ib.emit(Inst::CallIndirectAt {
            func_ty: inner_func_ty,
            source: sp.clone(),
        });
        // tag check on Option<item>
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
        // payload -> call f
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: in_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        let pslot = ib.new_raw_local(self, item_id);
        ib.emit(Inst::StoreLocal(pslot));
        ib.load_env_field(env_ptr_ty, env_ty, 1);
        ib.emit(Inst::LoadLocal(pslot));
        let f_func_ty = self.ty_id(&Ty::Closure {
            params: vec![item.clone()],
            ret: Box::new(out_item.clone()),
            is_move: false,
        });
        let _ = item_ptr;
        ib.emit(Inst::CallIndirectAt {
            func_ty: f_func_ty,
            source: sp.clone(),
        });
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
        ib.finish(self, format!("__iter_map_{a}_{b}"))
    }

    /// copied: env { inner }; next = inner().map(|p| *p)
    pub(super) fn build_copied_next(
        &mut self,
        item: &Ty,
        inner_iter: &Ty,
        env_ty: TypeId,
        env_ptr_ty: TypeId,
        span: &SourceSpan,
    ) -> usize {
        let sp = span.clone();
        let inner_func_ty = self.ty_id(inner_iter);
        let out_item = match item {
            Ty::Ref { inner, .. } => (**inner).clone(),
            _ => item.clone(),
        };
        let out_opt = self.ty_id(&Ty::Option(Box::new(out_item.clone())));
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
        ib.emit(Inst::LoadLocal(scrut));
        ib.emit(Inst::TaggedEnumPayloadAt {
            ty: in_opt,
            variant_idx: 0,
            field_idx: 0,
            source: sp.clone(),
        });
        // Deref the &T payload.
        if let Ty::Ref { inner, .. } = item {
            let pid = self.ty_id(inner);
            let pptr = self.cx.table.intern(TypeKind::Pointer {
                target: pid,
                qualifiers: Default::default(),
                allow_arithmetic: false,
            });
            ib.emit(Inst::LoadPtrAt {
                ptr_ty: pptr,
                volatile: false,
                atomic: false,
                source: sp.clone(),
            });
        }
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
        ib.finish(self, format!("__iter_copied_{a}"))
    }
}
