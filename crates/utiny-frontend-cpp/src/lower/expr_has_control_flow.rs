use super::*;

// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    /// True if lowering `e` seals block terminators mid-expression (ternary,
    /// short-circuit && / ||). The operand stack must be empty at every block
    /// terminator, so callers must stash in-flight values in locals first.
    pub(super) fn expr_has_control_flow(e: &CheckedExpr) -> bool {
        use super::super::ast::BinOp as B;
        match &e.kind {
            CheckedExprKind::Ternary { .. } => true,
            CheckedExprKind::Binary { op, lhs, rhs } => {
                matches!(op, B::LogAnd | B::LogOr)
                    || Self::expr_has_control_flow(lhs)
                    || Self::expr_has_control_flow(rhs)
            }
            CheckedExprKind::Cast { expr, .. }
            | CheckedExprKind::Unary { expr, .. }
            | CheckedExprKind::DerivedToBasePtr { expr, .. } => Self::expr_has_control_flow(expr),
            CheckedExprKind::CallDirect { args, .. } => {
                args.iter().any(Self::expr_has_control_flow)
            }
            // Optional::value_or lowers to a branchy select.
            CheckedExprKind::StlOp { op, .. } => matches!(op, StlCallOp::OptValueOr(_)),
            _ => false,
        }
    }

    /// Pop the top-of-stack value into a fresh local; returns the slot.
    pub(super) fn stash_top(&mut self, fb: &mut FnBuilder, ty: &CppType) -> usize {
        let t = self.ty(ty);
        let tmp = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(tmp, t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        tmp
    }

    /// Lowers a call argument list, honoring reference parameters (lowered as addresses).
    pub(super) fn lower_call_args(
        &mut self,
        fb: &mut FnBuilder,
        mangled: &str,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        let params = self.params_of(mangled).unwrap_or_default();
        // Receiver (`this`) is pushed separately by the caller, so when the callee
        // has a `this` param and one fewer user args, skip it in the mapping.
        let offset = if !params.is_empty() && args.len() + 1 == params.len() {
            1
        } else {
            0
        };
        // If any argument has control flow, block terminators would fire with
        // earlier args still on the operand stack: stash each arg in a local
        // right after lowering, then reload them in order.
        let any_cf = args.iter().any(Self::expr_has_control_flow);
        let mut stashed: Vec<usize> = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let is_ref_param = params.get(i + offset).is_some_and(|p| p.is_ref());
            // Receiver (`this` pointer param) for a class object: take its
            // address (materializing prvalue temporaries first).
            let is_this_ptr = params
                .get(i + offset)
                .is_some_and(|p| matches!(p, CppType::Pointer { .. }))
                && matches!(a.ty.strip_ref(), CppType::Class(_));
            if is_this_ptr {
                if a.cat == ValueCat::LValue {
                    self.lower_addr_of(fb, a, bag);
                } else {
                    self.lower_arg_addr(fb, a, bag);
                }
            } else if is_ref_param && !matches!(a.ty, CppType::Pointer { .. } | CppType::NullptrT) {
                self.lower_arg_addr(fb, a, bag);
            } else {
                self.lower_expr(fb, a, bag);
            }
            if any_cf {
                let sty = if is_this_ptr || is_ref_param {
                    CppType::Pointer {
                        pointee: Box::new(a.ty.strip_ref().clone()),
                        is_const: false,
                    }
                } else {
                    a.ty.clone()
                };
                let s = self.stash_top(fb, &sty);
                stashed.push(s);
            }
        }
        for s in stashed {
            fb.emit(InstructionV2::LoadLocal(s));
        }
    }

    /// Lowers an argument bound to a reference parameter: lvalues -> address,
    /// prvalues -> materialized temporary.
    pub(super) fn lower_arg_addr(
        &mut self,
        fb: &mut FnBuilder,
        a: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        if a.cat == ValueCat::LValue {
            self.lower_addr_of(fb, a, bag);
        } else {
            // Materialize the temporary to a stack cell and take its address.
            let t = self.ty(&a.ty);
            let pt = self.table.intern(TypeKind::Pointer {
                target: t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::StackAllocAt {
                ptr_ty: pt,
                count_on_stack: false,
                readonly: false,
                source: self.sp(),
            });
            let slot = fb.alloc_local(pt);
            fb.emit(InstructionV2::Local(slot, pt));
            fb.emit(InstructionV2::StoreLocal(slot));
            self.lower_expr(fb, a, bag);
            let tmp = fb.alloc_local(t);
            fb.emit(InstructionV2::Local(tmp, t));
            fb.emit(InstructionV2::StoreLocal(tmp));
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: pt,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::LoadLocal(slot));
        }
    }
}
