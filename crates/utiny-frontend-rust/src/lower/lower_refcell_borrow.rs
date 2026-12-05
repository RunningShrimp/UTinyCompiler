use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_refcell_borrow(
        &mut self,
        recv: &Expr,
        mutable: bool,
        ty: &Ty,
        span: &SourceSpan,
    ) {
        let recv_ty = self.expr_ty(recv);
        // Evaluate the RefCell handle (through Rc deref if needed).
        let cell_front: Ty = match &recv_ty {
            Ty::RefCell(_) => recv_ty.clone(),
            Ty::Rc(inner) => (**inner).clone(),
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::RefCell(_) => (**inner).clone(),
                Ty::Rc(rc) => (**rc).clone(),
                _ => recv_ty.clone(),
            },
            _ => recv_ty.clone(),
        };
        let cell_ty = self.ty_id(&cell_front);
        let ptr_target = match &cell_front {
            Ty::RefCell(e) => self.ty_id(e),
            _ => self.ty_id(&Ty::Infer),
        };
        let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: ptr_target,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Evaluate the cell handle twice: once for borrow, once for the release env.
        let cell_slot = self.new_cell_slot(&cell_front);
        self.alloc_cell(cell_slot);
        self.lower_expr(recv);
        // Deref through Rc layers to reach the RefCell handle.
        match &recv_ty {
            Ty::Rc(_) => {
                let rc_ty = self.ty_id(&recv_ty);
                self.emit(Inst::RcDerefAt {
                    rc_ty,
                    source: span.clone(),
                });
            }
            Ty::Ref { inner, .. } => {
                if let Ty::Rc(_) = inner.as_ref() {
                    let rc_ty = self.ty_id(inner);
                    self.emit(Inst::RcDerefAt {
                        rc_ty,
                        source: span.clone(),
                    });
                }
            }
            _ => {}
        }
        self.store_slot(cell_slot);
        // Borrow.
        self.load_slot(cell_slot);
        self.emit(Inst::RefCellBorrowAt {
            cell_ty,
            ptr_ty,
            mutable,
            source: span.clone(),
        });
        // Guard value = the raw pointer; register release cleanup with the cell handle.
        let guard_slot = self.new_cell_slot(ty);
        self.alloc_cell(guard_slot);
        self.store_slot(guard_slot);
        self.register_refcell_release(&cell_front, mutable, move |fl| {
            fl.load_slot(cell_slot);
        });
        self.load_slot(guard_slot);
    }

    /// Lowers unwrap on an Option/Result value already on the stack.
    pub(super) fn lower_unwrap(&mut self, recv_ty: &Ty, is_result: bool, span: &SourceSpan) {
        let scrut_front = peel_ty(recv_ty);
        let payload_front = match &scrut_front {
            Ty::Option(t) => (**t).clone(),
            Ty::Result(t, _) => (**t).clone(),
            _ => Ty::Infer,
        };
        let result = self.new_cell_slot(&payload_front);
        self.alloc_cell(result);
        let e = self.ty_id(&scrut_front);
        let scrut_slot = self.new_cell_slot(&scrut_front);
        self.alloc_cell(scrut_slot);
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
        let panic_block = self.new_block();
        let end_block = self.new_block();
        self.branch(ok_block, panic_block);
        self.set_block(ok_block);
        self.load_slot(scrut_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: span.clone(),
        });
        self.store_slot(result);
        self.jump(end_block);
        self.set_block(panic_block);
        let msg = if is_result {
            "called `Result::unwrap()` on an `Err` value"
        } else {
            "called `Option::unwrap()` on a `None` value"
        };
        self.emit_panic_str(msg, span);
        self.jump(end_block);
        self.set_block(end_block);
        self.load_slot(result);
    }
}
