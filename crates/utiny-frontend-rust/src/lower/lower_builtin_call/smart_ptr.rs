use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_smart_ptr(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::RcNew => {
                self.lower_expr(&args[0]);
                let rc_ty = self.ty_id(ty);
                self.emit(Inst::RcNewAt {
                    rc_ty,
                    mutable: false,
                    source: span.clone(),
                });
            }
            B::RcClone => {
                let rc_ty = self.ty_id(ty);
                let aty = self.expr_ty(&args[0]);
                self.lower_expr(&args[0]);
                if matches!(aty, Ty::Ref { .. }) {
                    let pty = self.ty_id(&aty);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: pty,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    });
                }
                self.emit(Inst::RcClone { rc_ty });
            }
            B::RcStrongCount => {
                let aty = self.expr_ty(&args[0]);
                self.lower_expr(&args[0]);
                let peeled = crate::sema::peel_refs_ty(&aty);
                if matches!(aty, Ty::Ref { .. }) {
                    let pty = self.ty_id(&aty);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: pty,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    });
                }
                let rc_ty = self.ty_id(&peeled);
                self.emit(Inst::RcStrongCount { rc_ty });
                self.emit_cast(
                    &Ty::Int(crate::types::IntKind::U64),
                    &Ty::Int(crate::types::IntKind::Usize),
                );
            }
            B::RefCellNew => {
                self.lower_expr(&args[0]);
                let cell_ty = self.ty_id(ty);
                self.emit(Inst::RefCellNewAt {
                    cell_ty,
                    source: span.clone(),
                });
            }
            B::RefCellBorrow | B::RefCellBorrowMut => {
                self.lower_refcell_borrow(
                    receiver.expect("borrow receiver"),
                    matches!(b, B::RefCellBorrowMut),
                    ty,
                    span,
                );
            }
            B::BoxNew => {
                // Use the ARGUMENT's concrete type: the expr's own type may have
                // been unified to `Box<dyn Trait>` by an unsizing coercion.
                let arg_ty = self.expr_ty(&args[0]);
                let ptr_ty = self.ty_id(&Ty::Box(Box::new(arg_ty)));
                let heap_slot = self.new_raw_slot(ptr_ty);
                self.emit(Inst::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span.clone(),
                });
                self.emit(Inst::StoreLocal(heap_slot));
                self.emit(Inst::LoadLocal(heap_slot));
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                // Stack: [heap_ptr, value]
                self.emit(Inst::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span.clone(),
                });
                self.emit(Inst::LoadLocal(heap_slot));
            }
            _ => unreachable!("smart_ptr builtins stay in the smart_ptr family"),
        }
    }
}
