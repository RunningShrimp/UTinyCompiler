use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_string(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::StrFromCStr => {
                self.lower_expr(fb, &args[0], bag);
                let ccp = self.const_char_ptr_ty();
                let s_id = self.table.string_id();
                let idx = self.import_idx("__utiny_cpp_cstr_to_str", vec![ccp], vec![s_id]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrFromLiteral(bytes) => {
                fb.emit(InstructionV2::ConstString(bytes.clone()));
            }
            StlCallOp::StrSize | StlCallOp::StrEmpty => {
                self.lower_expr(fb, &args[0], bag);
                fb.emit(InstructionV2::StringLen);
                if matches!(op, StlCallOp::StrEmpty) {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i64t,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::StrPushBack => {
                // args: [str, char]
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_byte_to_str",
                    vec![self.table.i32_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                // store back into args[0]
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::StrAppend | StlCallOp::StrConcat => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                if matches!(op, StlCallOp::StrAppend) {
                    self.lower_store(fb, &args[0], bag);
                    // leave the updated string value on the stack
                    self.lower_expr(fb, &args[0], bag);
                }
            }
            StlCallOp::StrAppendCStr => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let ccp = self.const_char_ptr_ty();
                let s_id = self.table.string_id();
                let idx = self.import_idx("__utiny_cpp_cstr_to_str", vec![ccp], vec![s_id]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::StrSubstr => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_str_substr",
                    {
                        vec![
                            self.table.string_id(),
                            self.table.u64_id(),
                            self.table.u64_id(),
                        ]
                    },
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrFind | StlCallOp::StrRFind => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let sym = if matches!(op, StlCallOp::StrFind) {
                    "__utiny_cpp_str_find"
                } else {
                    "__utiny_cpp_str_rfind"
                };
                let idx = self.import_idx(
                    sym,
                    {
                        vec![
                            self.table.string_id(),
                            self.table.string_id(),
                            self.table.u64_id(),
                        ]
                    },
                    vec![self.table.u64_id()],
                );
                let u64t = self.table.u64_id();
                fb.emit(InstructionV2::ConstInt { ty: u64t, bits: 0 });
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrCompare
            | StlCallOp::StrEq
            | StlCallOp::StrNe
            | StlCallOp::StrLt
            | StlCallOp::StrLe
            | StlCallOp::StrGt
            | StlCallOp::StrGe => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_str_compare",
                    vec![self.table.string_id(), self.table.string_id()],
                    vec![self.table.i32_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                let (cmp_op, val) = match op {
                    StlCallOp::StrEq => (CompareOpV2::Eq, 0u64),
                    StlCallOp::StrNe => (CompareOpV2::Ne, 0u64),
                    StlCallOp::StrLt => (CompareOpV2::Lt, 0u64),
                    StlCallOp::StrLe => (CompareOpV2::Le, 0u64),
                    StlCallOp::StrGt => (CompareOpV2::Gt, 0u64),
                    StlCallOp::StrGe => (CompareOpV2::Ge, 0u64),
                    _ => (CompareOpV2::Eq, 0u64),
                };
                if !matches!(op, StlCallOp::StrCompare) {
                    let i32t = self.table.i32_id();
                    fb.emit(InstructionV2::ConstInt {
                        ty: i32t,
                        bits: val,
                    });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i32t,
                        op: cmp_op,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::StrCStr => {
                self.lower_expr(fb, &args[0], bag);
                let s_id = self.table.string_id();
                let ccp = self.const_char_ptr_ty();
                let idx = self.import_idx("__utiny_cpp_str_to_cstr", vec![s_id], vec![ccp]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrIndex => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StringIndexAt { source: self.sp() });
            }
            StlCallOp::StrClear => {
                fb.emit(InstructionV2::ConstString(Vec::new()));
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::StrBegin | StlCallOp::StrEnd => {
                // String iterator = struct { s: String, i: i64 }
                self.lower_expr(fb, &args[0], bag);
                let s_slot = fb.alloc_local(self.table.string_id());
                fb.emit(InstructionV2::Local(s_slot, self.table.string_id()));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                self.emit_iter_struct(fb, &args[0].ty, s_slot, matches!(op, StlCallOp::StrEnd));
            }
            StlCallOp::ToStringI64 | StlCallOp::ToStringU64 | StlCallOp::ToStringF64 => {
                self.lower_expr(fb, &args[0], bag);
                let sym = match op {
                    StlCallOp::ToStringI64 => "__utiny_cpp_format_i64",
                    StlCallOp::ToStringU64 => "__utiny_cpp_format_u64",
                    _ => "__utiny_cpp_format_f64",
                };
                let idx =
                    self.import_idx(sym, vec![self.table.i64_id()], vec![self.table.string_id()]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::Stoi => {
                self.lower_expr(fb, &args[0], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_parse_i64",
                    vec![self.table.string_id()],
                    vec![self.table.i64_id(), self.table.bool_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                // Returns (i64, bool); take the i64, truncated to int
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                // Stack: [i64, bool]; drop bool, keep i64
                fb.emit(InstructionV2::StoreLocal(ok_slot));
                self.emit_cast(fb, &CppType::LongLong, &CppType::Int, &CppType::LongLong);
            }
            StlCallOp::Stod => {
                self.lower_expr(fb, &args[0], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_parse_f64",
                    vec![self.table.string_id()],
                    vec![self.table.f64_id(), self.table.bool_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                fb.emit(InstructionV2::StoreLocal(ok_slot));
            }
            _ => unreachable!("string STL operations are dispatched from lower_stl_op"),
        }
    }
}
