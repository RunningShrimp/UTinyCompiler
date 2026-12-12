use super::*;

mod init_list;
mod object_lifecycle;

// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_expr(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        match &e.kind {
            CheckedExprKind::IntLit(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstInt {
                    ty: t,
                    bits: *v as u64,
                });
            }
            CheckedExprKind::UIntLit(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstInt { ty: t, bits: *v });
            }
            CheckedExprKind::BoolLit(b) => fb.emit(InstructionV2::ConstBool(*b)),
            CheckedExprKind::CharLit(c) => {
                let t = self.table.i8_id();
                fb.emit(InstructionV2::ConstInt {
                    ty: t,
                    bits: *c as u64,
                });
            }
            CheckedExprKind::FloatLit(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstFloat {
                    ty: t,
                    bits: v.to_bits(),
                });
            }
            CheckedExprKind::StrLit(bytes) => {
                fb.emit(InstructionV2::ConstString(bytes.clone()));
                // C string decay to char* (IR String -> Pointer, N-28).
                if matches!(&e.ty, CppType::Pointer { pointee, .. }
                    if matches!(**pointee, CppType::Char))
                {
                    fb.emit(InstructionV2::CastAt {
                        from: self.table.string_id(),
                        to: self.ty(&e.ty),
                        mode: utiny_ir::v2::CastMode::StrToPtr,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::Nullptr => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstNull(t));
            }
            CheckedExprKind::StaticConst(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstInt {
                    ty: t,
                    bits: *v as u64,
                });
            }
            CheckedExprKind::This | CheckedExprKind::Var(_) => {
                self.lower_var_read(fb, e, bag);
            }
            CheckedExprKind::FuncRef(name) => {
                // Function value (for indirect calls)
                let idx = match self.call_target(name) {
                    CallTarget::Direct(i) => i,
                    CallTarget::Extern(_) => self.cleanup_thunk(name, &CppType::Void),
                };
                let ft = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstFunc {
                    ty: ft,
                    function: idx,
                });
            }
            CheckedExprKind::Unary { op, expr } => self.lower_unary(fb, *op, expr, &e.ty, bag),
            CheckedExprKind::PostIncDec { is_inc, expr } => {
                self.lower_post_incdec(fb, *is_inc, expr, bag)
            }
            CheckedExprKind::Binary { op, lhs, rhs } => self.lower_binary(fb, *op, lhs, rhs, bag),
            CheckedExprKind::Assign { op, lhs, rhs } => self.lower_assign(fb, *op, lhs, rhs, bag),
            CheckedExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let rt = self.ty(&e.ty);
                let result = fb.alloc_local(rt);
                fb.emit(InstructionV2::Local(result, rt));
                self.lower_expr(fb, cond, bag);
                let then_bb = fb.new_block();
                let else_bb = fb.new_block();
                let merge_bb = fb.new_block();
                fb.seal(TerminatorV2::Branch {
                    if_true: then_bb,
                    if_false: else_bb,
                });
                fb.goto(then_bb);
                self.lower_expr(fb, then_expr, bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(else_bb);
                self.lower_expr(fb, else_expr, bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(merge_bb);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            CheckedExprKind::CallDirect { mangled, args } => {
                self.lower_call_args(fb, mangled, args, bag);
                match self.call_target(mangled) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            CheckedExprKind::CallVirtual {
                receiver,
                base_class,
                vtable_slot,
                args,
            } => {
                self.lower_virtual_call(fb, receiver, base_class, *vtable_slot, args, bag);
            }
            CheckedExprKind::CallIndirect { callee, args } => {
                self.lower_expr(fb, callee, bag);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                let ft = self.ty(&callee.ty);
                fb.emit(InstructionV2::CallIndirectAt {
                    func_ty: ft,
                    source: self.sp(),
                });
            }
            CheckedExprKind::Construct {
                class_name,
                ctor_mangled,
                args,
                is_aggregate,
            } => {
                self.lower_construct(
                    fb,
                    class_name,
                    ctor_mangled.as_deref(),
                    args,
                    *is_aggregate,
                    &e.ty,
                    bag,
                );
            }
            CheckedExprKind::FieldAccess {
                base,
                is_arrow,
                owner_class,
                field_idx,
                base_path,
            } => {
                self.lower_field_access(
                    fb,
                    base,
                    *is_arrow,
                    owner_class,
                    *field_idx,
                    base_path,
                    bag,
                );
            }
            CheckedExprKind::ArrayIndex { base, index } => {
                let base_stripped = base.ty.strip_ref().clone();
                if matches!(base_stripped, CppType::Pointer { .. }) {
                    // a[i] ≡ *(a + i) — pointer subscript (same shape as the C11
                    // frontend's index.rs): PtrAddAt then LoadPtrAt.
                    let ptr_ty = self.ty(&base_stripped);
                    self.lower_expr(fb, base, bag);
                    self.lower_expr(fb, index, bag);
                    fb.emit(InstructionV2::PtrAddAt {
                        ptr_ty,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                } else {
                    // IndexArrayAt pops the index first, then the array value.
                    self.lower_expr(fb, base, bag);
                    self.lower_expr(fb, index, bag);
                    let at = self.ty(&base.ty.strip_ref().clone());
                    fb.emit(InstructionV2::IndexArrayAt {
                        ty: at,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::Cast { expr, from, to } => {
                self.lower_expr(fb, expr, bag);
                if matches!(to, CppType::Void) && !matches!(from, CppType::Void) {
                    // `(void)x`: discard the computed value into a scratch local
                    let t = self.ty(&from.strip_ref().clone());
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                } else {
                    self.emit_cast(fb, from, to, &expr.ty);
                }
            }
            CheckedExprKind::DerivedToBasePtr {
                expr,
                base_path,
                target_ptr_ty: _,
            } => {
                // Pointer-valued receivers evaluate directly; object receivers take address.
                if matches!(expr.ty, CppType::Pointer { .. } | CppType::NullptrT) {
                    self.lower_expr(fb, expr, bag);
                } else {
                    self.lower_addr_of(fb, expr, bag);
                }
                // Walk base path via FieldPtr; navigate from the pointee class.
                let mut cur_ty = match &expr.ty {
                    CppType::Pointer { pointee, .. } => (**pointee).clone(),
                    other => other.strip_ref().clone(),
                };
                for fidx in base_path {
                    let cur_ir = self.ty(&cur_ty);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_ty = self.field_type_of(&cur_ty, *fidx);
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ty,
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
            CheckedExprKind::NewObj {
                elem_ty,
                ctor_mangled,
                args,
                array_len,
            } => {
                self.lower_new_obj(fb, elem_ty, ctor_mangled, args, array_len, bag);
            }
            CheckedExprKind::DeleteObj {
                expr,
                elem_ty,
                dtor_mangled,
                ..
            } => {
                self.lower_delete_obj(fb, expr, elem_ty, dtor_mangled, bag);
            }
            CheckedExprKind::MoveExpr(inner) => {
                self.lower_expr(fb, inner, bag);
            }
            CheckedExprKind::MakeLambda {
                lambda_id,
                captures,
            } => {
                self.lower_make_lambda(fb, *lambda_id, captures, bag);
            }
            CheckedExprKind::StlOp { op, args } => {
                self.lower_stl_op(fb, op, args, &e.ty, bag);
            }
            CheckedExprKind::InitList(elems) => {
                self.lower_init_list(fb, e, elems, bag);
            }
            CheckedExprKind::OStreamRef { .. } => {
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            }
            CheckedExprKind::Endl => {
                fb.emit(InstructionV2::ConstString(b"\n".to_vec()));
            }
            CheckedExprKind::Error => {
                fb.emit(InstructionV2::ConstUnit);
            }
        }
    }
}
