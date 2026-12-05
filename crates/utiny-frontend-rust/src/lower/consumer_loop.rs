use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Emits a `while let Some(item) = iter.next()` loop; `body` runs with the item on
    /// stack and receives the (loop-head, loop-end) blocks for explicit edges.
    pub(super) fn consumer_loop(
        &mut self,
        iter_slot: usize,
        item: &Ty,
        span: &SourceSpan,
        body: impl Fn(&mut Self, usize, usize),
    ) {
        let test_b = self.new_block();
        let body_b = self.new_block();
        let end_b = self.new_block();
        self.jump(test_b);
        self.set_block(test_b);
        let iter_front = self.slot_front_tys[iter_slot].clone();
        let next_ty = self.ty_id(&iter_front);
        self.load_slot(iter_slot);
        self.emit(Inst::CallIndirectAt {
            func_ty: next_ty,
            source: span.clone(),
        });
        let opt_front = Ty::Option(Box::new(item.clone()));
        let opt_slot = self.new_cell_slot(&opt_front);
        self.alloc_cell(opt_slot);
        self.store_slot(opt_slot);
        self.load_slot(opt_slot);
        let e = self.ty_id(&opt_front);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        self.branch(body_b, end_b);
        self.set_block(body_b);
        self.load_slot(opt_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: span.clone(),
        });
        body(self, test_b, end_b);
        self.set_block(end_b);
    }

    pub(super) fn lower_iter_collect(&mut self, item: &Ty, ty: &Ty, span: &SourceSpan) {
        let iter_front = Ty::Iter {
            item: Box::new(item.clone()),
            kind: super::super::types::IterKind::Adapter,
        };
        let iter_slot = self.new_cell_slot(&iter_front);
        self.alloc_cell(iter_slot);
        self.store_slot(iter_slot);
        let vec_slot = self.new_cell_slot(ty);
        self.alloc_cell(vec_slot);
        self.emit_zero_value(ty);
        self.store_slot(vec_slot);
        let slice_ty = self.ty_id(ty);
        self.consumer_loop(iter_slot, item, span, |fl, head, _end| {
            let item_slot = fl.new_cell_slot(item);
            fl.alloc_cell(item_slot);
            fl.store_slot(item_slot);
            fl.load_slot(vec_slot);
            fl.load_slot(item_slot);
            fl.emit(Inst::SliceAppendAt {
                slice_ty,
                source: span.clone(),
            });
            fl.store_slot(vec_slot);
            fl.jump(head);
        });
        self.load_slot(vec_slot);
    }

    // ------------------------------------------------------------------
    // Iterator adapters (closure-producing)
    // ------------------------------------------------------------------

    pub(super) fn lower_adapter(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        args: &[Expr],
        item: &Ty,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        use BuiltinMethod as B;
        let recv_iter_ty = self.expr_ty(recv);
        let out_item = match ty {
            Ty::Iter { item, .. } => (**item).clone(),
            _ => item.clone(),
        };
        // Evaluate the inner iterator (and adapter argument) into env fields.
        let inner_func_ty = self.ty_id(&recv_iter_ty);
        let mut env_fields: Vec<TypeId> = vec![inner_func_ty];
        let mut extra: Vec<(&str, TypeId)> = Vec::new();
        let mut push_extra = |_fl: &mut Self, name: &'static str, fid: TypeId| {
            env_fields.push(fid);
            extra.push((name, fid));
        };
        match b {
            B::IterMap | B::IterFilter | B::IterFilterMap => {
                let f_ty = self.expr_ty(&args[0]);
                let f_id = self.ty_id(&f_ty);
                push_extra(self, "f", f_id);
            }
            B::IterZip => {
                let other_ty = self.expr_ty(&args[0]);
                let other_iter = match &other_ty {
                    Ty::Iter { .. } => other_ty.clone(),
                    Ty::Vec(_) | Ty::Ref { .. } => Ty::Iter {
                        item: Box::new(match &other_ty {
                            Ty::Vec(e) => (**e).clone(),
                            Ty::Ref { inner, .. } => match inner.as_ref() {
                                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                                    mutable: false,
                                    lifetime: None,
                                    inner: Box::new((**e).clone()),
                                },
                                _ => Ty::Infer,
                            },
                            _ => Ty::Infer,
                        }),
                        kind: super::super::types::IterKind::Adapter,
                    },
                    _ => other_ty.clone(),
                };
                let oid = self.ty_id(&other_iter);
                push_extra(self, "other", oid);
            }
            B::IterTake | B::IterSkip => {
                let i64_id = self.cx.table.i64_id();
                push_extra(self, "remaining", i64_id);
            }
            B::IterEnumerate => {
                let i64_id = self.cx.table.i64_id();
                push_extra(self, "i", i64_id);
                let eid = self.ty_id(item);
                push_extra(self, "elem", eid);
            }
            _ => {}
        }
        if matches!(b, B::IterFilter | B::IterFilterMap) {
            let eid = self.ty_id(item);
            push_extra(self, "elem", eid);
        }
        let kind_name = match b {
            B::IterMap => "map",
            B::IterFilter => "filter",
            B::IterFilterMap => "filter_map",
            B::IterCopied => "copied",
            B::IterTake => "take",
            B::IterSkip => "skip",
            B::IterRev => "rev",
            B::IterEnumerate => "enumerate",
            B::IterZip => "zip",
            _ => "iter",
        };
        let field_key: Vec<String> = env_fields.iter().map(|t| t.0.to_string()).collect();
        let env_ty = self.cx.make_struct_type(
            &format!("__iterenv_{}_{}", kind_name, field_key.join("_")),
            &env_fields,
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
        // Push env field values in declaration order: inner, then extras.
        self.lower_expr(recv);
        for (name, _) in &extra {
            match *name {
                "f" => {
                    self.lower_expr(&args[0]);
                }
                "other" => {
                    // Materialize the second iterator.
                    let other_ty = self.expr_ty(&args[0]);
                    if matches!(other_ty, Ty::Iter { .. }) {
                        self.lower_expr(&args[0]);
                    } else {
                        self.lower_expr(&args[0]);
                        let base = peel_ty(&other_ty);
                        self.make_slice_iterator(&base, span);
                    }
                }
                "remaining" => {
                    let arg_ty = self.expr_ty(&args[0]);
                    self.lower_expr(&args[0]);
                    self.emit_cast(&arg_ty, &Ty::Int(super::super::types::IntKind::I64));
                }
                "i" => {
                    self.const_i64(0);
                }
                "elem" => {
                    self.emit_zero_value(item);
                }
                _ => {}
            }
        }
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
        // Build the next fn.
        let next_fn =
            self.adapter_next_fn(b, item, &out_item, &recv_iter_ty, env_ty, env_ptr_ty, span);
        let func_ty = self.ty_id(ty);
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: next_fn,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}
