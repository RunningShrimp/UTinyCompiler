use super::*;

// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_var_read(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        _bag: &mut DiagnosticBag,
    ) {
        // `this` is a prvalue pointer: produce it directly (no dereference).
        if matches!(e.kind, CheckedExprKind::This) {
            if let Some((slot, _)) = fb.lookup("this") {
                fb.emit(InstructionV2::LoadLocal(slot));
            } else {
                fb.emit(InstructionV2::ConstUnit);
            }
            return;
        }
        let name = match &e.kind {
            CheckedExprKind::Var(n) => n.as_str(),
            _ => unreachable!(),
        };
        let found = fb.lookup(name).map(|(s, t)| (s, t.clone()));
        if let Some((slot, vty)) = found {
            // Convention: every declared variable's slot holds a *T pointer to its storage.
            fb.emit(InstructionV2::LoadLocal(slot));
            let vt = self.ty(&vty);
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: vt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        } else {
            fb.emit(InstructionV2::ConstUnit);
        }
    }

    pub(super) fn lower_addr_of(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        // Produces the *address* of an lvalue expression on the stack.
        match &e.kind {
            CheckedExprKind::Var(name) => {
                if let Some((slot, _)) = fb.lookup(name) {
                    fb.emit(InstructionV2::LoadLocal(slot));
                } else {
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            CheckedExprKind::This => {
                if let Some((slot, _)) = fb.lookup("this") {
                    fb.emit(InstructionV2::LoadLocal(slot));
                } else {
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            CheckedExprKind::Unary { op, expr } if *op == super::super::ast::UnaryOp::Deref => {
                self.lower_expr(fb, expr, bag);
            }
            CheckedExprKind::Unary { op, .. } if *op == super::super::ast::UnaryOp::AddrOf => {
                self.lower_expr(fb, e, bag);
            }
            // Pointer-valued expressions are already addresses.
            CheckedExprKind::StlOp { op, args }
                if matches!(op, StlCallOp::UniqueDeref(_) | StlCallOp::SharedDeref(_)) =>
            {
                // `*smart_ptr` as an address: the smart pointer's stored raw
                // pointer IS the pointee address (skip the final value load).
                match op {
                    StlCallOp::UniqueDeref(_) => {
                        self.lower_expr(fb, &args[0], bag);
                    }
                    StlCallOp::SharedDeref(inner) => {
                        let get_op = StlCallOp::SharedGet(inner.clone());
                        let get_args = args.to_vec();
                        self.lower_stl_op(fb, &get_op, &get_args, &e.ty, bag);
                    }
                    _ => unreachable!(),
                }
            }
            CheckedExprKind::DerivedToBasePtr { .. }
            | CheckedExprKind::MoveExpr(_)
            | CheckedExprKind::Cast { .. } => {
                self.lower_expr(fb, e, bag);
            }
            CheckedExprKind::FieldAccess {
                base,
                is_arrow: _,
                owner_class: _,
                field_idx,
                base_path,
            } => {
                self.lower_addr_of(fb, base, bag);
                let mut cur_ty = base.ty.strip_ref().clone();
                for fidx in base_path.iter().chain(std::iter::once(field_idx)) {
                    let cur_ir = self.ty(&cur_ty);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_ir = self.field_type_of(&cur_ty, *fidx);
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: cp,
                        field_idx: *fidx,
                        out_ptr_ty: out,
                    });
                    cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
                }
            }
            _ => {
                // Fall back: evaluate into a temp slot and take its address
                self.lower_expr(fb, e, bag);
                let t = self.ty(&e.ty);
                let slot = fb.alloc_local(self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }));
                let pt = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(slot));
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

    /// Lowers `e` and stashes the result into a fresh local; safe across branches.
    pub(super) fn stash_expr(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) -> usize {
        self.lower_expr(fb, e, bag);
        // Reads of reference-typed expressions yield the pointee value, so the
        // stash slot must use the stripped (value) type.
        let t = self.ty(&e.ty.strip_ref().clone());
        let tmp = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(tmp, t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        tmp
    }

    pub(super) fn field_type_of(&mut self, base: &CppType, fidx: usize) -> TypeId {
        let ct = self.field_cpp_type_of(base, fidx);
        self.ty(&ct)
    }

    pub(super) fn field_cpp_type_of(&mut self, base: &CppType, fidx: usize) -> CppType {
        let CppType::Class(cn) = base.strip_ref() else {
            return CppType::Error;
        };
        let Some(ci) = self.unit.classes.get(cn) else {
            return CppType::Error;
        };
        if ci.is_polymorphic && ci.has_own_vptr && fidx == 0 {
            return CppType::Error; // vptr field not addressable as C++ type
        }
        if let Some(b) = ci.bases.iter().find(|b| b.field_idx == fidx) {
            return CppType::Class(b.base_class.clone());
        }
        if let Some(f) = ci.fields.iter().find(|f| f.field_idx == fidx) {
            return f.ty.clone();
        }
        CppType::Error
    }
}
