use super::*;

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
                // IndexArrayAt pops the index first, then the array value.
                self.lower_expr(fb, base, bag);
                self.lower_expr(fb, index, bag);
                let at = self.ty(&base.ty.strip_ref().clone());
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: at,
                    source: self.sp(),
                });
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
                let et = self.ty(elem_ty);
                let ep = self.table.intern(TypeKind::Pointer {
                    target: et,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                if let Some(len) = array_len {
                    self.lower_expr(fb, len, bag);
                    fb.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ep,
                        count_on_stack: true,
                        source: self.sp(),
                    });
                } else {
                    fb.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ep,
                        count_on_stack: false,
                        source: self.sp(),
                    });
                }
                let slot = fb.alloc_local(ep);
                fb.emit(InstructionV2::Local(slot, ep));
                fb.emit(InstructionV2::StoreLocal(slot));
                if let Some(cm) = ctor_mangled {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    for a in args {
                        self.lower_expr(fb, a, bag);
                    }
                    match self.call_target(cm) {
                        CallTarget::Direct(idx) => {
                            fb.emit(InstructionV2::CallDirect { function: idx })
                        }
                        CallTarget::Extern(idx) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                        }
                    }
                }
                if let CppType::Class(cn) = elem_ty {
                    self.emit_vptr_setup_for_var(fb, cn, slot);
                }
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            CheckedExprKind::DeleteObj {
                expr,
                elem_ty,
                dtor_mangled,
                ..
            } => {
                self.lower_expr(fb, expr, bag);
                let et = self.ty(elem_ty);
                let ep = self.table.intern(TypeKind::Pointer {
                    target: et,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let slot = fb.alloc_local(ep);
                fb.emit(InstructionV2::Local(slot, ep));
                fb.emit(InstructionV2::StoreLocal(slot));
                if let Some(dm) = dtor_mangled {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    match self.call_target(dm) {
                        CallTarget::Direct(idx) => {
                            fb.emit(InstructionV2::CallDirect { function: idx })
                        }
                        CallTarget::Extern(idx) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                        }
                    }
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::HeapFreeAt {
                    ptr_ty: ep,
                    source: self.sp(),
                });
            }
            CheckedExprKind::MoveExpr(inner) => {
                self.lower_expr(fb, inner, bag);
            }
            CheckedExprKind::MakeLambda {
                lambda_id,
                captures,
            } => {
                // Build env: allocate a struct of captures on the heap
                let lam = self
                    .unit
                    .lambdas
                    .iter()
                    .find(|l| l.id == *lambda_id)
                    .cloned();
                let fn_idx = self.lambda_fn_idx(*lambda_id, lam.as_ref());
                if captures.is_empty() {
                    let i8t = self.table.i8_id();
                    let envp = self.table.intern(TypeKind::Pointer {
                        target: i8t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::ConstNull(envp));
                    let cft = lam
                        .as_ref()
                        .map(|l| self.lambda_closure_ft(l))
                        .unwrap_or_else(|| {
                            self.table.intern(TypeKind::Func {
                                params: vec![],
                                results: vec![],
                                is_closure: true,
                            })
                        });
                    fb.emit(InstructionV2::MakeClosure {
                        func_ty: cft,
                        function: fn_idx,
                        env_ptr_ty: Some(envp),
                    });
                } else {
                    // env struct type
                    let cap_tys: Vec<TypeId> =
                        captures.iter().map(|(_, t, _)| self.ty(t)).collect();
                    let (size, align, offsets) = self.layout_fields(&cap_tys);
                    let env_fields: Vec<StructFieldDef> = captures
                        .iter()
                        .zip(&offsets)
                        .map(|((n, t, _), off)| StructFieldDef {
                            name: n.clone(),
                            ty: self.ty(t),
                            byte_offset: *off,
                            bitfield: None,
                            embedded: false,
                        })
                        .collect();
                    let env_nominal =
                        self.nominal(CLASS_PREFIX, &format!("__lambda_env_{lambda_id}"));
                    let env_ty = self.table.intern(TypeKind::Struct {
                        nominal_id: env_nominal,
                        fields: env_fields,
                        size,
                        align,
                        has_flex_array: false,
                    });
                    let env_ptr = self.table.intern(TypeKind::Pointer {
                        target: env_ty,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: env_ptr,
                        count_on_stack: false,
                        source: self.sp(),
                    });
                    let env_slot = fb.alloc_local(env_ptr);
                    fb.emit(InstructionV2::Local(env_slot, env_ptr));
                    fb.emit(InstructionV2::StoreLocal(env_slot));
                    for (i, (n, t, by_ref)) in captures.iter().enumerate() {
                        fb.emit(InstructionV2::LoadLocal(env_slot));
                        let ft = self.ty(t);
                        let fp = self.table.intern(TypeKind::Pointer {
                            target: ft,
                            qualifiers: Qualifiers::default(),
                            allow_arithmetic: true,
                        });
                        fb.emit(InstructionV2::FieldPtr {
                            ptr_ty: env_ptr,
                            field_idx: i,
                            out_ptr_ty: fp,
                        });
                        // Load the captured variable (by value or by ref)
                        let var_e = CheckedExpr {
                            kind: CheckedExprKind::Var(n.clone()),
                            ty: t.clone(),
                            cat: ValueCat::LValue,
                            span: 0..0,
                        };
                        let _ = by_ref;
                        self.lower_expr(fb, &var_e, bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: fp,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                    fb.emit(InstructionV2::LoadLocal(env_slot));
                    let closure_ft = lam
                        .as_ref()
                        .map(|l| self.lambda_closure_ft(l))
                        .unwrap_or_else(|| {
                            self.table.intern(TypeKind::Func {
                                params: vec![],
                                results: vec![],
                                is_closure: true,
                            })
                        });
                    fb.emit(InstructionV2::MakeClosure {
                        func_ty: closure_ft,
                        function: fn_idx,
                        env_ptr_ty: Some(env_ptr),
                    });
                }
            }
            CheckedExprKind::StlOp { op, args } => {
                self.lower_stl_op(fb, op, args, &e.ty, bag);
            }
            CheckedExprKind::InitList(elems) => {
                // Build array value
                let arr_ty = self.ty(&e.ty);
                let len = elems.len() as u64;
                let _ = arr_ty;
                let elem_ty = elems
                    .first()
                    .map(|x| self.ty(&x.ty))
                    .unwrap_or(self.table.i64_id());
                let slice_arr = self.table.intern(TypeKind::Array { elem: elem_ty, len });
                let arr_ptr_ty = self.table.intern(TypeKind::Pointer {
                    target: slice_arr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let slot = fb.alloc_local(arr_ptr_ty);
                fb.emit(InstructionV2::Local(slot, arr_ptr_ty));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: arr_ptr_ty,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(slot));
                for (i, el) in elems.iter().enumerate() {
                    let ep = self.table.intern(TypeKind::Pointer {
                        target: elem_ty,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::ConstInt {
                        ty: i64t,
                        bits: i as u64,
                    });
                    fb.emit(InstructionV2::PtrAddAt {
                        ptr_ty: ep,
                        source: self.sp(),
                    });
                    self.lower_expr(fb, el, bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ep,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                let arr_ptr = self.table.intern(TypeKind::Pointer {
                    target: slice_arr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: arr_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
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
