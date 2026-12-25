use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn emit_format_value(
        &mut self,
        fb: &mut FnBuilder,
        arg: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        // Format the value as String (for ostream <<)
        match &arg.ty {
            CppType::Class(cn) if cn == "std::string" || cn == "std::string_view" => {
                self.lower_expr(fb, arg, bag);
            }
            CppType::Class(_) => {
                self.lower_expr(fb, arg, bag);
            }
            CppType::Pointer { .. } => {
                self.lower_expr(fb, arg, bag);
                let ccp = self.const_char_ptr_ty();
                let s_id = self.table.string_id();
                let idx = self.import_idx("__utiny_cpp_cstr_to_str", vec![ccp], vec![s_id]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::Char | CppType::SChar | CppType::UChar => {
                self.lower_expr(fb, arg, bag);
                let i32t = self.table.i32_id();
                let from = self.ty(&arg.ty);
                if from != i32t {
                    fb.emit(InstructionV2::CastAt {
                        from,
                        to: i32t,
                        mode: CastMode::IntToInt,
                        source: self.sp(),
                    });
                }
                let idx = self.import_idx(
                    "__utiny_cpp_byte_to_str",
                    vec![i32t],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::ULong | CppType::ULongLong => {
                self.lower_expr(fb, arg, bag);
                self.emit_cast_int_to(fb, &arg.ty, self.table.u64_id());
                let idx = self.import_idx(
                    "__utiny_cpp_format_u64",
                    vec![self.table.u64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::Float | CppType::Double => {
                self.lower_expr(fb, arg, bag);
                if arg.ty == CppType::Float {
                    let from = self.table.f32_id();
                    let to = self.table.f64_id();
                    fb.emit(InstructionV2::CastAt {
                        from,
                        to,
                        mode: CastMode::FloatToFloat,
                        source: self.sp(),
                    });
                }
                let idx = self.import_idx(
                    "__utiny_cpp_format_f64",
                    vec![self.table.f64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::Bool => {
                self.lower_expr(fb, arg, bag);
                let i64t = self.table.i64_id();
                let bt = self.table.bool_id();
                fb.emit(InstructionV2::CastAt {
                    from: bt,
                    to: i64t,
                    mode: CastMode::BoolToInt,
                    source: self.sp(),
                });
                let idx = self.import_idx(
                    "__utiny_cpp_format_i64",
                    vec![self.table.i64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            _ => {
                self.lower_expr(fb, arg, bag);
                self.emit_cast_int_to(fb, &arg.ty, self.table.i64_id());
                let idx = self.import_idx(
                    "__utiny_cpp_format_i64",
                    vec![self.table.i64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
        }
    }

    /// Casts an integer-family value on the stack to the given integer width.
    fn emit_cast_int_to(&mut self, fb: &mut FnBuilder, from_ty: &CppType, to: TypeId) {
        let from = self.ty(from_ty);
        if from != to {
            let mode = if *from_ty == CppType::Bool {
                CastMode::BoolToInt
            } else {
                CastMode::IntToInt
            };
            fb.emit(InstructionV2::CastAt {
                from,
                to,
                mode,
                source: self.sp(),
            });
        }
    }

    /// Widens an integer/float value on the operand stack to `to`'s width when needed.
    pub(super) fn emit_stream_write(
        &mut self,
        fb: &mut FnBuilder,
        arg: &CheckedExpr,
        is_err: bool,
        bag: &mut DiagnosticBag,
    ) {
        self.emit_format_value(fb, arg, bag);
        let sym = if is_err {
            "__utiny_cpp_write_stderr_str"
        } else {
            "__utiny_cpp_write_stdout_str"
        };
        let idx = self.import_idx(sym, vec![self.table.string_id()], vec![self.table.i64_id()]);
        fb.emit(InstructionV2::CallExtern { import_idx: idx });
        // result of write is i64; discard
        let tmp = fb.alloc_local(self.table.i64_id());
        fb.emit(InstructionV2::Local(tmp, self.table.i64_id()));
        fb.emit(InstructionV2::StoreLocal(tmp));
    }
}

// ============================================================================
// Lambda lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_lambda_body(&mut self, l: &CheckedLambda, bag: &mut DiagnosticBag) {
        let Some(&fn_idx) = self.lambda_fns.get(&l.id) else {
            self.lambda_fn_idx(l.id, Some(l));
            return self.lower_lambda_body(l, bag);
        };
        let params: Vec<TypeId> = {
            let sig = self.fn_sigs.get(&l.mangled).expect("lambda sig");
            sig.params.clone()
        };
        let ret_count = if matches!(l.ret_type, CppType::Void) {
            0
        } else {
            1
        };
        let mut fb = FnBuilder::new(params.clone(), ret_count);
        // Bind env captures from env pointer (param 0)
        if !l.captures.is_empty() {
            let env_ty = {
                let cap_tys: Vec<TypeId> = l.captures.iter().map(|(_, t, _)| self.ty(t)).collect();
                let (size, align, offsets) = self.layout_fields(&cap_tys);
                {
                    let env_fields: Vec<StructFieldDef> = l
                        .captures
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
                    let env_nominal = self.nominal(CLASS_PREFIX, &format!("__lambda_env_{}", l.id));
                    self.table.intern(TypeKind::Struct {
                        nominal_id: env_nominal,
                        fields: env_fields,
                        size,
                        align,
                        has_flex_array: false,
                        flex_member: None,
                    })
                }
            };
            let env_ptr = self.table.intern(TypeKind::Pointer {
                target: env_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            for (i, (n, t, _)) in l.captures.iter().enumerate() {
                // env (param 0, already the env struct ptr), FieldPtr, load
                fb.emit(InstructionV2::LoadLocal(0));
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
                let cell_ptr = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let _ = cell_ptr;
                let slot = fb.alloc_local(fp);
                fb.emit(InstructionV2::Local(slot, fp));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.declare(n, slot, t);
            }
        }
        fb.push_scope();
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        for (i, p) in l.params.iter().enumerate() {
            let slot = fb.alloc_local(self.ty(&p.ty));
            let pt = self.ptr_ty(&p.ty);
            fb.emit(InstructionV2::Local(slot, pt));
            fb.emit(InstructionV2::StackAllocAt {
                ptr_ty: pt,
                count_on_stack: false,
                readonly: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(slot));
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::LoadLocal(i + 1));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: pt,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.declare(&p.name, slot, &p.ty);
        }
        for s in &l.body {
            self.lower_stmt(&mut fb, s, bag);
        }
        if !fb.sealed() {
            let sd = fb.scope_depth;
            self.emit_scope_exits(&mut fb, sd);
            // Missing return in lambda: return nothing (count checked by verifier)
            fb.seal(TerminatorV2::Return { count: 0 });
        }
        self.functions[fn_idx] = FunctionIrV2 {
            name: l.mangled.clone(),
            params,
            results: if ret_count == 1 {
                vec![self.ty(&l.ret_type)]
            } else {
                Vec::new()
            },
            entry: 0,
            blocks: fb.blocks,
        };
    }
}
