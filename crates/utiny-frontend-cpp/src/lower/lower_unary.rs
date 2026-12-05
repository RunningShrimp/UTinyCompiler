use super::*;

// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_unary(
        &mut self,
        fb: &mut FnBuilder,
        op: super::super::ast::UnaryOp,
        inner: &CheckedExpr,
        result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        use super::super::ast::UnaryOp as U;
        match op {
            U::Deref => {
                self.lower_expr(fb, inner, bag);
                let pt = self.ty(&inner.ty);
                let _ = pt;
                let target = self.ty(result_ty.strip_ref());
                let ptr = self.table.intern(TypeKind::Pointer {
                    target,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            U::AddrOf => {
                self.lower_addr_of(fb, inner, bag);
            }
            U::Neg => {
                self.lower_expr(fb, inner, bag);
                let t = self.ty(&inner.ty);
                if inner.ty.is_float() {
                    fb.emit(InstructionV2::FloatOpAt {
                        ty: t,
                        op: utiny_ir::v2::inst::FloatOp::Neg,
                        source: self.sp(),
                    });
                } else {
                    fb.emit(InstructionV2::IntOpAt {
                        ty: t,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                }
            }
            U::Pos => {
                self.lower_expr(fb, inner, bag);
            }
            U::BitNot => {
                self.lower_expr(fb, inner, bag);
                let t = self.ty(&inner.ty);
                fb.emit(InstructionV2::IntOpAt {
                    ty: t,
                    op: IntOp::BitNot,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
            }
            U::LogNot => {
                self.lower_expr(fb, inner, bag);
                fb.emit(InstructionV2::Not);
            }
            U::PreInc | U::PreDec => {
                // x = x +/- 1, result = new value
                let delta: u64 = 1;
                let is_inc = op == U::PreInc;
                self.lower_addr_of(fb, inner, bag);
                let t = self.ty(&inner.ty.strip_ref().clone());
                let ptr = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let slot = fb.alloc_local(ptr);
                fb.emit(InstructionV2::Local(slot, ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt { ty: t, bits: delta });
                fb.emit(InstructionV2::IntOpAt {
                    ty: t,
                    op: if is_inc { IntOp::Add } else { IntOp::Sub },
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
                // Stash new value, then write back through addr
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
            }
        }
    }

    pub(super) fn lower_post_incdec(
        &mut self,
        fb: &mut FnBuilder,
        is_inc: bool,
        inner: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_addr_of(fb, inner, bag);
        let t = self.ty(&inner.ty.strip_ref().clone());
        let ptr = self.table.intern(TypeKind::Pointer {
            target: t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let slot = fb.alloc_local(ptr);
        fb.emit(InstructionV2::Local(slot, ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        // old value
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let old = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(old, t));
        fb.emit(InstructionV2::StoreLocal(old));
        // new = old +/- 1
        fb.emit(InstructionV2::LoadLocal(old));
        fb.emit(InstructionV2::ConstInt { ty: t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: t,
            op: if is_inc { IntOp::Add } else { IntOp::Sub },
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        // Stash new value, then write back through addr
        let tmp = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(tmp, t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadLocal(tmp));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(old));
    }

    pub(super) fn lower_binary(
        &mut self,
        fb: &mut FnBuilder,
        op: super::super::ast::BinOp,
        lhs: &CheckedExpr,
        rhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        use super::super::ast::BinOp as B;
        // Short-circuit logical operators
        if op == B::LogAnd || op == B::LogOr {
            let bt = self.table.bool_id();
            let result = fb.alloc_local(bt);
            fb.emit(InstructionV2::Local(result, bt));
            self.lower_expr(fb, lhs, bag);
            let rhs_bb = fb.new_block();
            let short_bb = fb.new_block();
            let merge_bb = fb.new_block();
            let short_val = op != B::LogAnd;
            fb.seal(TerminatorV2::Branch {
                if_true: if op == B::LogAnd { rhs_bb } else { short_bb },
                if_false: if op == B::LogAnd { short_bb } else { rhs_bb },
            });
            fb.goto(rhs_bb);
            self.lower_expr(fb, rhs, bag);
            fb.emit(InstructionV2::StoreLocal(result));
            fb.seal(TerminatorV2::Jump { target: merge_bb });
            fb.goto(short_bb);
            fb.emit(InstructionV2::ConstBool(short_val));
            fb.emit(InstructionV2::StoreLocal(result));
            fb.seal(TerminatorV2::Jump { target: merge_bb });
            fb.goto(merge_bb);
            fb.emit(InstructionV2::LoadLocal(result));
            return;
        }
        // If the RHS seals blocks mid-expression, the LHS value may not sit on
        // the operand stack across those terminators: stash it in a local.
        let rhs_cf = Self::expr_has_control_flow(rhs);
        self.lower_expr(fb, lhs, bag);
        let lhs_slot = if rhs_cf {
            Some(self.stash_top(fb, &lhs.ty))
        } else {
            None
        };
        self.lower_expr(fb, rhs, bag);
        if let Some(ls) = lhs_slot {
            let rs = self.stash_top(fb, &rhs.ty);
            fb.emit(InstructionV2::LoadLocal(ls));
            fb.emit(InstructionV2::LoadLocal(rs));
        }
        let t = self.ty(&lhs.ty);
        let int_op = |o: B| -> Option<IntOp> {
            match o {
                B::Add => Some(IntOp::Add),
                B::Sub => Some(IntOp::Sub),
                B::Mul => Some(IntOp::Mul),
                B::Div => Some(IntOp::Div),
                B::Mod => Some(IntOp::Rem),
                B::BitAnd => Some(IntOp::BitAnd),
                B::BitOr => Some(IntOp::BitOr),
                B::BitXor => Some(IntOp::BitXor),
                B::Shl => Some(IntOp::Shl),
                B::Shr => Some(IntOp::Shr),
                _ => None,
            }
        };
        if let Some(io) = int_op(op) {
            if lhs.ty.is_float() {
                let fo = match op {
                    B::Add => utiny_ir::v2::inst::FloatOp::Add,
                    B::Sub => utiny_ir::v2::inst::FloatOp::Sub,
                    B::Mul => utiny_ir::v2::inst::FloatOp::Mul,
                    B::Div => utiny_ir::v2::inst::FloatOp::Div,
                    B::Mod => utiny_ir::v2::inst::FloatOp::Div,
                    _ => unreachable!(),
                };
                fb.emit(InstructionV2::FloatOpAt {
                    ty: t,
                    op: fo,
                    source: self.sp(),
                });
            } else {
                fb.emit(InstructionV2::IntOpAt {
                    ty: t,
                    op: io,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
            }
            return;
        }
        let cmp = |o: B| -> CompareOpV2 {
            match o {
                B::Eq => CompareOpV2::Eq,
                B::Ne => CompareOpV2::Ne,
                B::Lt => CompareOpV2::Lt,
                B::Le => CompareOpV2::Le,
                B::Gt => CompareOpV2::Gt,
                B::Ge => CompareOpV2::Ge,
                _ => CompareOpV2::Eq,
            }
        };
        fb.emit(InstructionV2::CompareAt {
            ty: t,
            op: cmp(op),
            source: self.sp(),
        });
    }
}
