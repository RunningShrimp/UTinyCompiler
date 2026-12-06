use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_result_combine(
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
        let (ok_ty, err_ty) = match &scrut_front {
            Ty::Result(t, er) => ((**t).clone(), (**er).clone()),
            _ => (Ty::Infer, Ty::Infer),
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
        let ok_block = self.new_block();
        let err_block = self.new_block();
        let end_block = self.new_block();
        let result = self.new_cell_slot(ty);
        self.alloc_cell(result);
        self.branch(ok_block, err_block);
        // Ok arm.
        self.set_block(ok_block);
        match b {
            BuiltinMethod::ResultMap | BuiltinMethod::ResultAndThen => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: span.clone(),
                });
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    let tmp = self.new_cell_slot(&ok_ty);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    self.lower_expr(f);
                    self.load_slot(tmp);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                    let ret_unit = match &fty {
                        Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } => {
                            matches!(ret.resolve_defaults().strip_lifetimes(), Ty::Unit)
                        }
                        _ => false,
                    };
                    if ret_unit {
                        self.const_bool(false);
                    }
                    // `map` wraps the closure result in `Ok`; `and_then` already
                    // returns a `Result`.
                    if matches!(b, BuiltinMethod::ResultMap) {
                        let res_ty = self.ty_id(ty);
                        self.emit(Inst::MakeTaggedEnum {
                            ty: res_ty,
                            variant_idx: 0,
                        });
                    }
                } else {
                    self.emit_zero_value(ty);
                }
                self.store_slot(result);
            }
            BuiltinMethod::ResultMapErr => {
                // Re-wrap the Ok payload unchanged (`map_err` only touches Err).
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
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        // Err arm.
        self.set_block(err_block);
        match b {
            BuiltinMethod::ResultMap | BuiltinMethod::ResultAndThen => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 1,
                    field_idx: 0,
                    source: span.clone(),
                });
                let res_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                self.store_slot(result);
            }
            BuiltinMethod::ResultMapErr => {
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 1,
                    field_idx: 0,
                    source: span.clone(),
                });
                if let Some(f) = closure_arg {
                    let fty = self.expr_ty(f);
                    let tmp = self.new_cell_slot(&err_ty);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    self.lower_expr(f);
                    self.load_slot(tmp);
                    let cft = self.ty_id(&fty);
                    self.emit(Inst::CallIndirectAt {
                        func_ty: cft,
                        source: span.clone(),
                    });
                    // A unit-returning closure pushes nothing; the enum payload
                    // still needs a (placeholder) value.
                    let ret_unit = match &fty {
                        Ty::Closure { ret, .. } | Ty::FnPtr { ret, .. } => {
                            matches!(ret.resolve_defaults().strip_lifetimes(), Ty::Unit)
                        }
                        _ => false,
                    };
                    if ret_unit {
                        self.const_bool(false);
                    }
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
            _ => {
                self.emit_zero_value(ty);
                self.store_slot(result);
            }
        }
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }

    /// `expr?`: unwrap-or-early-return.
    pub(super) fn lower_try(&mut self, inner: &Expr, span: &SourceSpan) {
        let inner_ty = self.expr_ty(inner);
        let scrut_front = peel_ty(&inner_ty);
        let e = self.ty_id(&scrut_front);
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
        self.lower_expr(inner);
        self.store_slot(scrut_slot);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: span.clone(),
        });
        let ok_block = self.new_block();
        let err_block = self.new_block();
        let end_block = self.new_block();
        self.branch(ok_block, err_block);
        self.set_block(ok_block);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: span.clone(),
        });
        // The verifier requires an empty operand stack at block boundaries:
        // stash the payload in a cell across the jump, reload in `end_block`.
        let payload_front = match &scrut_front {
            Ty::Result(t, _) => (**t).clone(),
            Ty::Option(t) => (**t).clone(),
            _ => Ty::Infer,
        };
        let payload_slot = self.new_cell_slot(&payload_front);
        self.alloc_cell(payload_slot);
        self.store_slot(payload_slot);
        self.jump(end_block);
        self.set_block(err_block);
        match &scrut_front {
            Ty::Result(_, _) => {
                // Return Err(e) from the current function.
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 1,
                    field_idx: 0,
                    source: span.clone(),
                });
                let ret_front = self
                    .fdef
                    .ret_ty
                    .subst(&self.subst)
                    .resolve_defaults()
                    .strip_lifetimes();
                let res_ty = self.ty_id(&ret_front);
                self.emit(Inst::MakeTaggedEnum {
                    ty: res_ty,
                    variant_idx: 1,
                });
                if let Some(slot) = self.ret_slot {
                    self.store_slot(slot);
                }
                self.jump(self.ret_block);
            }
            Ty::Option(_) => {
                // Return None.
                let ret_front = self
                    .fdef
                    .ret_ty
                    .subst(&self.subst)
                    .resolve_defaults()
                    .strip_lifetimes();
                let opt_ty = self.ty_id(&ret_front);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
                if let Some(slot) = self.ret_slot {
                    self.store_slot(slot);
                }
                self.jump(self.ret_block);
            }
            _ => {
                self.jump(self.ret_block);
            }
        }
        self.set_block(end_block);
        self.load_slot(payload_slot);
    }
}
