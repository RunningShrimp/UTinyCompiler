use super::*;

// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    /// Stores the value on the operand stack into the lvalue `lhs`.
    pub(super) fn lower_store(
        &mut self,
        fb: &mut FnBuilder,
        lhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        match &lhs.kind {
            CheckedExprKind::Var(name) => {
                if let Some((slot, vty)) = fb.lookup(name) {
                    let _ = vty;
                    let t = self.ty(&lhs.ty.strip_ref().clone());
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::LoadLocal(tmp));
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
            CheckedExprKind::FieldAccess { .. } | CheckedExprKind::Unary { .. } => {
                let t = self.ty(&lhs.ty.strip_ref().clone());
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_addr_of(fb, lhs, bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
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
            CheckedExprKind::ArrayIndex { .. } => {
                let t = self.ty(&lhs.ty.strip_ref().clone());
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_addr_of(fb, lhs, bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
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
                self.lower_stl_store(fb, op, args, bag);
            }
            _ => {}
        }
    }

    pub(super) fn lower_stl_store_local(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        tmp: usize,
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::VecIndex(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterDeref(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(it_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(it_slot));
                let et = self.ty(elem);
                let s_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 0,
                });
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
            }
            _ => {}
        }
    }

    fn lower_stl_store(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::VecIndex(elem) => {
                // args[0][args[1]] = value (value on stack)
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                // map[key] = value (value on stack)
                let vt = self.ty(v);
                let tmp = fb.alloc_local(vt);
                fb.emit(InstructionV2::Local(tmp, vt));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let kt = self.ty(k);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterDeref(elem) => {
                // *iter = value (value on stack): slice[i] = value
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                // load iterator s and i
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(it_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(it_slot));
                let s_ty = self.table.intern(TypeKind::Slice { elem: et });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 0,
                });
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
                let _ = i64t;
            }
            _ => {}
        }
    }

    pub(super) fn emit_cast(
        &mut self,
        fb: &mut FnBuilder,
        from: &CppType,
        to: &CppType,
        _src_ty: &CppType,
    ) {
        if from == to || *to == CppType::Error {
            return;
        }
        let from_t = self.ty(from);
        let to_t = self.ty(to);
        if from_t == to_t {
            return;
        }
        let mode = if matches!(from, CppType::NullptrT) && matches!(to, CppType::Pointer { .. }) {
            Some(CastMode::PtrToPtr)
        } else if *from == CppType::Bool && to.is_int() && *to != CppType::Bool {
            Some(CastMode::BoolToInt)
        } else if *to == CppType::Bool && *from != CppType::Bool {
            Some(CastMode::ScalarToBool)
        } else if from.is_float() && to.is_int() {
            Some(CastMode::FloatToIntC11)
        } else if from.is_int() && to.is_float() {
            Some(CastMode::IntToFloat)
        } else if from.is_float() && to.is_float() {
            Some(CastMode::FloatToFloat)
        } else if from.is_int() && to.is_int() {
            Some(CastMode::IntToInt)
        } else if from.is_int() && matches!(to, CppType::Pointer { .. }) {
            Some(CastMode::IntToPtr)
        } else if *to == CppType::Bool {
            Some(CastMode::ScalarToBool)
        } else if matches!(from, CppType::Pointer { .. }) && matches!(to, CppType::Pointer { .. }) {
            Some(CastMode::PtrToPtr)
        } else if matches!(from, CppType::Pointer { .. }) && *to == CppType::Bool {
            Some(CastMode::ScalarToBool)
        } else if matches!(from, CppType::Pointer { .. }) && to.is_int()
            || from.is_int() && matches!(to, CppType::Pointer { .. })
        {
            Some(CastMode::PtrToPtr)
        } else {
            None
        };
        if let Some(m) = mode {
            fb.emit(InstructionV2::CastAt {
                from: from_t,
                to: to_t,
                mode: m,
                source: self.sp(),
            });
        }
    }
}
