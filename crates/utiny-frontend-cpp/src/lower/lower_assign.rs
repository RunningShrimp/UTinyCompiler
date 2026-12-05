use super::*;

// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_assign(
        &mut self,
        fb: &mut FnBuilder,
        op: super::super::ast::AssignOp,
        lhs: &CheckedExpr,
        rhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        use super::super::ast::AssignOp as A;
        if op == A::Assign {
            let tmp = self.stash_expr(fb, rhs, bag);
            self.lower_store_local(fb, lhs, tmp, bag);
            // Assignment expression evaluates to the assigned value: reload
            fb.emit(InstructionV2::LoadLocal(tmp));
            return;
        }
        // Compound assignment: lhs = lhs op rhs
        let bin_op = match op {
            A::AddAssign => super::super::ast::BinOp::Add,
            A::SubAssign => super::super::ast::BinOp::Sub,
            A::MulAssign => super::super::ast::BinOp::Mul,
            A::DivAssign => super::super::ast::BinOp::Div,
            A::ModAssign => super::super::ast::BinOp::Mod,
            A::BitAndAssign => super::super::ast::BinOp::BitAnd,
            A::BitOrAssign => super::super::ast::BinOp::BitOr,
            A::BitXorAssign => super::super::ast::BinOp::BitXor,
            A::ShlAssign => super::super::ast::BinOp::Shl,
            A::ShrAssign => super::super::ast::BinOp::Shr,
            A::Assign => unreachable!(),
        };
        // Compound assignment on StlOp lvalues uses read-modify-write through
        // the container ops (slice/map set), not raw address-of.
        if let CheckedExprKind::StlOp {
            op: lop,
            args: largs,
        } = &lhs.kind
        {
            return self.lower_compound_stl(fb, lop, largs, bin_op, rhs, lhs, bag);
        }
        // addr = &lhs; old = *addr; new = old op rhs; *addr = new; result = new
        self.lower_addr_of(fb, lhs, bag);
        let t = self.ty(&lhs.ty.strip_ref().clone());
        let ptr = self.table.intern(TypeKind::Pointer {
            target: t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let addr_slot = fb.alloc_local(ptr);
        fb.emit(InstructionV2::Local(addr_slot, ptr));
        fb.emit(InstructionV2::StoreLocal(addr_slot));
        fb.emit(InstructionV2::LoadLocal(addr_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // For string += (StrAppend via StlOp), the checker emits Binary instead; here handle numeric
        let old_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(old_slot, t));
        fb.emit(InstructionV2::StoreLocal(old_slot));
        fb.emit(InstructionV2::LoadLocal(old_slot));
        self.lower_expr(fb, rhs, bag);
        // String append special case (lhs may be a reference to std::string)
        if matches!(lhs.ty.strip_ref(), CppType::Class(cn) if cn == "std::string")
            && bin_op == super::super::ast::BinOp::Add
        {
            fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
        } else if lhs.ty.is_float() {
            let fo = match bin_op {
                super::super::ast::BinOp::Add => utiny_ir::v2::inst::FloatOp::Add,
                super::super::ast::BinOp::Sub => utiny_ir::v2::inst::FloatOp::Sub,
                super::super::ast::BinOp::Mul => utiny_ir::v2::inst::FloatOp::Mul,
                super::super::ast::BinOp::Div => utiny_ir::v2::inst::FloatOp::Div,
                _ => utiny_ir::v2::inst::FloatOp::Add,
            };
            fb.emit(InstructionV2::FloatOpAt {
                ty: t,
                op: fo,
                source: self.sp(),
            });
        } else {
            let io = match bin_op {
                super::super::ast::BinOp::Add => IntOp::Add,
                super::super::ast::BinOp::Sub => IntOp::Sub,
                super::super::ast::BinOp::Mul => IntOp::Mul,
                super::super::ast::BinOp::Div => IntOp::Div,
                super::super::ast::BinOp::Mod => IntOp::Rem,
                super::super::ast::BinOp::BitAnd => IntOp::BitAnd,
                super::super::ast::BinOp::BitOr => IntOp::BitOr,
                super::super::ast::BinOp::BitXor => IntOp::BitXor,
                super::super::ast::BinOp::Shl => IntOp::Shl,
                super::super::ast::BinOp::Shr => IntOp::Shr,
                _ => IntOp::Add,
            };
            fb.emit(InstructionV2::IntOpAt {
                ty: t,
                op: io,
                overflow: OverflowMode::Wrapping,
                source: self.sp(),
            });
        }
        let new_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(new_slot, t));
        fb.emit(InstructionV2::StoreLocal(new_slot));
        fb.emit(InstructionV2::LoadLocal(addr_slot));
        fb.emit(InstructionV2::LoadLocal(new_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(new_slot));
    }

    /// Read-modify-write compound assignment for StlOp lvalues (slice/map element).
    #[allow(clippy::too_many_arguments)]
    fn lower_compound_stl(
        &mut self,
        fb: &mut FnBuilder,
        lop: &StlCallOp,
        largs: &[CheckedExpr],
        bin_op: super::super::ast::BinOp,
        rhs: &CheckedExpr,
        lhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        // 1. Read the current element value via the read op
        let read_op = match lop {
            StlCallOp::IterDeref(e) => StlCallOp::IterDeref(e.clone()),
            StlCallOp::VecIndex(e) => StlCallOp::VecIndex(e.clone()),
            StlCallOp::MapIndexGetOrInsert(k, v) => StlCallOp::MapAt(k.clone(), v.clone()),
            _ => {
                self.lower_expr(fb, rhs, bag);
                return;
            }
        };
        let read_expr = CheckedExpr {
            kind: CheckedExprKind::StlOp {
                op: read_op,
                args: largs.to_vec(),
            },
            ty: lhs.ty.clone(),
            cat: ValueCat::PRValue,
            span: lhs.span.clone(),
        };
        self.lower_expr(fb, &read_expr, bag);
        let t = self.ty(&lhs.ty.strip_ref().clone());
        let old_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(old_slot, t));
        fb.emit(InstructionV2::StoreLocal(old_slot));
        // 2. Compute new value
        fb.emit(InstructionV2::LoadLocal(old_slot));
        self.lower_expr(fb, rhs, bag);
        let io = match bin_op {
            super::super::ast::BinOp::Add => IntOp::Add,
            super::super::ast::BinOp::Sub => IntOp::Sub,
            super::super::ast::BinOp::Mul => IntOp::Mul,
            super::super::ast::BinOp::Div => IntOp::Div,
            super::super::ast::BinOp::Mod => IntOp::Rem,
            super::super::ast::BinOp::BitAnd => IntOp::BitAnd,
            super::super::ast::BinOp::BitOr => IntOp::BitOr,
            super::super::ast::BinOp::BitXor => IntOp::BitXor,
            super::super::ast::BinOp::Shl => IntOp::Shl,
            super::super::ast::BinOp::Shr => IntOp::Shr,
            _ => IntOp::Add,
        };
        fb.emit(InstructionV2::IntOpAt {
            ty: t,
            op: io,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        let new_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(new_slot, t));
        fb.emit(InstructionV2::StoreLocal(new_slot));
        // 3. Write back via the store op
        self.lower_stl_store_local(fb, lop, largs, new_slot, bag);
        fb.emit(InstructionV2::LoadLocal(new_slot));
    }

    /// Stores local slot `tmp`'s value into the lvalue `lhs`.
    pub(super) fn lower_store_local(
        &mut self,
        fb: &mut FnBuilder,
        lhs: &CheckedExpr,
        tmp: usize,
        bag: &mut DiagnosticBag,
    ) {
        match &lhs.kind {
            CheckedExprKind::Var(name) => {
                if let Some((slot, _)) = fb.lookup(name) {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::LoadLocal(tmp));
                    let t = self.ty(&lhs.ty.strip_ref().clone());
                    let ptr = self.table.intern(TypeKind::Pointer {
                        target: t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::FieldAccess { .. }
            | CheckedExprKind::Unary { .. }
            | CheckedExprKind::ArrayIndex { .. } => {
                self.lower_addr_of(fb, lhs, bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let t = self.ty(&lhs.ty.strip_ref().clone());
                let ptr = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            CheckedExprKind::StlOp { op, args } => {
                self.lower_stl_store_local(fb, op, args, tmp, bag);
            }
            _ => {}
        }
    }
}
