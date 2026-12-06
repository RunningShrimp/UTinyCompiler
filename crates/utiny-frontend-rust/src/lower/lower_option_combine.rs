use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Option/Result combinators & `?`
    // ------------------------------------------------------------------

    pub(super) fn lower_option_combine(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        closure_arg: Option<&Expr>,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        let recv_ty = self.expr_ty(recv);
        let scrut_front = peel_ty(&recv_ty);
        let e = self.ty_id(&scrut_front);
        let inner = match &scrut_front {
            Ty::Option(t) => (**t).clone(),
            _ => Ty::Infer,
        };
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
        self.lower_expr(recv);
        self.store_slot(scrut_slot);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        let some_block = self.new_block();
        let none_block = self.new_block();
        let end_block = self.new_block();
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        self.branch(some_block, none_block);
        self.set_block(some_block);
        // Payload available on stack for closures.
        match b {
            BuiltinMethod::OptionMap | BuiltinMethod::OptionAndThen => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                // `CallIndirectAt` takes `[closure, args..]`: the payload waits in a
                // cell while the closure is lowered (same order as `lower_result_combine`).
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    let tmp = self.new_cell_slot(&inner);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    self.lower_expr(f);
                    self.load_slot(tmp);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                    // A unit-returning closure pushes nothing; the `Some` payload
                    // (a bool stand-in for unit) still needs a value.
                    let ret_unit = match &fty {
                        Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } => {
                            matches!(ret.resolve_defaults().strip_lifetimes(), Ty::Unit)
                        }
                        _ => false,
                    };
                    if ret_unit {
                        self.const_bool(false);
                    }
                    // `map` wraps the closure result in `Some`; `and_then` already
                    // returns an `Option`.
                    if matches!(b, BuiltinMethod::OptionMap) {
                        let opt_ty = self.ty_id(ty);
                        self.emit(Inst::MakeTaggedEnum {
                            ty: opt_ty,
                            variant_idx: 0,
                        });
                    }
                } else {
                    self.emit_zero_value(ty);
                }
                self.store_slot(result);
            }
            BuiltinMethod::OptionUnwrapOrElse => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                self.store_slot(result);
            }
            BuiltinMethod::OptionOkOr => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
            }
            BuiltinMethod::OptionAsRef => {
                // Some(&payload): address of the payload inside a temp copy.
                let tmp = self.new_cell_slot(&inner);
                self.alloc_cell(tmp);
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                self.store_slot(tmp);
                self.addr_of(tmp);
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
            }
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        self.set_block(none_block);
        match b {
            BuiltinMethod::OptionMap | BuiltinMethod::OptionAndThen => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
            BuiltinMethod::OptionUnwrapOrElse => {
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    self.lower_expr(f);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                } else {
                    self.emit_zero_value(ty);
                }
                self.store_slot(result);
            }
            BuiltinMethod::OptionOkOr => {
                if let Some(err) = closure_arg {
                    self.lower_expr(err);
                } else {
                    self.emit_zero_value(&Ty::String);
                }
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            BuiltinMethod::OptionAsRef => {
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }
}
