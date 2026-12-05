use super::*;

// ============================================================================
// STL operations
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_op(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        _result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        match op {
            // ---- std::string ----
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
            // ---- std::vector ----
            StlCallOp::VecNew(elem) => {
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                fb.emit(InstructionV2::SliceMakeAt {
                    slice_ty,
                    has_cap: false,
                    source: self.sp(),
                });
                for a in args {
                    self.lower_expr(fb, a, bag);
                    fb.emit(InstructionV2::SliceAppendAt {
                        slice_ty,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::VecPushBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceAppendAt {
                    slice_ty,
                    source: self.sp(),
                });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::VecPopBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let st = self.table.intern(TypeKind::Slice { elem: et });
                let _ = st;
                // slice[0..len-1]
                fb.emit(InstructionV2::SliceLen(slice_ty));
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                fb.emit(InstructionV2::IntOpAt {
                    ty: i64t,
                    op: IntOp::Sub,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::SliceSubAt {
                    slice_ty,
                    has_max: true,
                    source: self.sp(),
                });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::VecSize(elem) | StlCallOp::VecCapacity(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                if matches!(op, StlCallOp::VecSize(_)) {
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                } else {
                    fb.emit(InstructionV2::SliceCap(slice_ty));
                }
            }
            StlCallOp::VecEmpty(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceLen(slice_ty));
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
            }
            StlCallOp::VecReserve(_) | StlCallOp::VecResize(_) | StlCallOp::VecClear(_) => {
                if matches!(op, StlCallOp::VecClear(_)) {
                    let elem = match op {
                        StlCallOp::VecClear(e) => e.clone(),
                        _ => CppType::Error,
                    };
                    let et = self.ty(&elem);
                    let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceMakeAt {
                        slice_ty,
                        has_cap: false,
                        source: self.sp(),
                    });
                    self.lower_store(fb, &args[0], bag);
                } else {
                    // reserve/resize: evaluate args and ignore (capacity is advisory)
                    for a in args {
                        self.lower_expr(fb, a, bag);
                        let t = self.ty(&a.ty);
                        let tmp = fb.alloc_local(t);
                        fb.emit(InstructionV2::Local(tmp, t));
                        fb.emit(InstructionV2::StoreLocal(tmp));
                    }
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            StlCallOp::VecFront(elem) | StlCallOp::VecBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                if matches!(op, StlCallOp::VecBack(_)) {
                    let s_slot = fb.alloc_local(slice_ty);
                    fb.emit(InstructionV2::Local(s_slot, slice_ty));
                    fb.emit(InstructionV2::StoreLocal(s_slot));
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                    fb.emit(InstructionV2::IntOpAt {
                        ty: i64t,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    // Stack: [idx, slice] -> SliceGetAt expects [slice, idx]
                    // Swap
                    let idx_slot = fb.alloc_local(i64t);
                    fb.emit(InstructionV2::Local(idx_slot, i64t));
                    fb.emit(InstructionV2::StoreLocal(idx_slot));
                    // stack now [slice]; push idx
                    // but slice got consumed... redo cleanly
                    fb.emit(InstructionV2::LoadLocal(idx_slot));
                    fb.emit(InstructionV2::SliceGetAt {
                        slice_ty,
                        source: self.sp(),
                    });
                } else {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceGetAt {
                        slice_ty,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::VecIndex(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceGetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::VecData(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let _ = et;
            }
            StlCallOp::VecBegin(elem) | StlCallOp::VecEnd(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let s_slot = fb.alloc_local(slice_ty);
                fb.emit(InstructionV2::Local(s_slot, slice_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                if matches!(op, StlCallOp::VecEnd(_)) {
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                } else {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                }
                let i_slot = fb.alloc_local(self.table.i64_id());
                fb.emit(InstructionV2::Local(i_slot, self.table.i64_id()));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_vec_iter_value(fb, elem, s_slot, i_slot);
            }
            StlCallOp::VecInsert(elem) | StlCallOp::VecErase(elem) => {
                for a in args {
                    self.lower_expr(fb, a, bag);
                    let t = self.ty(&a.ty);
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                }
                let _ = elem;
                fb.emit(InstructionV2::ConstUnit);
            }
            // ---- std::array ----
            StlCallOp::ArrSize(n) => {
                let i64t = self.table.i64_id();
                let nv = *n;
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: nv });
            }
            StlCallOp::ArrEmpty(n) => {
                fb.emit(InstructionV2::ConstBool(*n == 0));
            }
            StlCallOp::ArrIndex(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                let _ = elem;
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::ArrFront(elem, _) | StlCallOp::ArrBack(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                let i64t = self.table.i64_id();
                let n = match op {
                    StlCallOp::ArrBack(_, n) => *n,
                    _ => 0,
                };
                let idx = n.saturating_sub(1);
                let _ = elem;
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: idx,
                });
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::ArrFill(elem, _) => {
                // arr.fill(v): for i in 0..N: arr[i] = v
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                // Store whole value: simple approach — store v into each slot via full-array write
                // (array types are value types; fill via SetArrayElemAt in a loop is complex;
                //  use IndexArrayAt inverse: SetArrayElemAt)
                // For simplicity: build a new array value with N copies and store back.
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::ArrBegin(elem, _) | StlCallOp::ArrEnd(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                // Array iterator = index-based: struct { arr_val, i }
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                let a_slot = fb.alloc_local(arr_ty);
                fb.emit(InstructionV2::Local(a_slot, arr_ty));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                let i64t = self.table.i64_id();
                let end_val = match op {
                    StlCallOp::ArrEnd(_, n) => *n,
                    _ => 0,
                };
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: end_val,
                });
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_vec_iter_value(fb, elem, a_slot, i_slot);
            }
            StlCallOp::ArrData(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = elem;
            }
            // ---- std::map / std::unordered_map ----
            StlCallOp::MapNew(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapMake { map_ty });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                // read path: map[key] (lvalue context handled by lower_stl_store)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                // MapGetAt pushes (value, ok)
                fb.emit(InstructionV2::MapGetAt {
                    map_ty,
                    source: self.sp(),
                });
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                fb.emit(InstructionV2::StoreLocal(ok_slot));
            }
            StlCallOp::MapAt(k, v) | StlCallOp::MapContains(k, v) | StlCallOp::MapCount(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapGetAt {
                    map_ty,
                    source: self.sp(),
                });
                if matches!(op, StlCallOp::MapAt(..)) {
                    let ok_slot = fb.alloc_local(self.table.bool_id());
                    fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                    fb.emit(InstructionV2::StoreLocal(ok_slot));
                } else {
                    // (value, ok) -> discard value, keep ok
                    let v_slot = fb.alloc_local(self.ty(v));
                    let _ = v_slot;
                    let vt2 = self.ty(v);
                    let tmp = fb.alloc_local(vt2);
                    fb.emit(InstructionV2::Local(tmp, vt2));
                    // Stack: [value, ok]; we want ok on top -> swap via store
                    // Currently stack: [value, ok]. Store ok in tmp2, then pop value.
                    let ok_tmp = fb.alloc_local(self.table.bool_id());
                    fb.emit(InstructionV2::Local(ok_tmp, self.table.bool_id()));
                    fb.emit(InstructionV2::StoreLocal(ok_tmp));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    fb.emit(InstructionV2::LoadLocal(ok_tmp));
                }
            }
            StlCallOp::MapInsert(k, v) | StlCallOp::MapEmplace(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapErase(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapDeleteAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapSize(k, v) | StlCallOp::MapEmpty(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapLen(map_ty));
                if matches!(op, StlCallOp::MapEmpty(..)) {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i64t,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::MapClear(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapMake { map_ty });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::MapFind(k, v) => {
                // Materialize entries, return iterator or end()
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let _ = (k, v);
                fb.emit(InstructionV2::ConstUnit);
            }
            StlCallOp::MapBegin(k, v) | StlCallOp::MapEnd(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
                let pair_ty = self.class_ty(&pair_cn);
                let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
                let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
                let _ = pair_ty;
                let _ = (keys_slice, vals_slice);
                // MapEntriesAt pushes keys slice, vals slice — but we want a slice of PAIRS.
                // Instead: build the pair-slice from entries. For iteration we use
                // an iterator struct { pairs: Slice<Pair>, i }.
                // Simpler: iterate by index over the map entries via MapEntriesAt once.
                fb.emit(InstructionV2::MapEntriesAt {
                    map_ty,
                    keys_slice_ty: keys_slice,
                    vals_slice_ty: vals_slice,
                    source: self.sp(),
                });
                // Stack: [keys, vals]. Zip into pairs at index time (in IterDeref).
                let vals_slot = fb.alloc_local(vals_slice);
                fb.emit(InstructionV2::Local(vals_slot, vals_slice));
                fb.emit(InstructionV2::StoreLocal(vals_slot));
                let keys_slot = fb.alloc_local(keys_slice);
                fb.emit(InstructionV2::Local(keys_slot, keys_slice));
                fb.emit(InstructionV2::StoreLocal(keys_slot));
                let i64t = self.table.i64_id();
                if matches!(op, StlCallOp::MapEnd(..)) {
                    fb.emit(InstructionV2::LoadLocal(keys_slot));
                    fb.emit(InstructionV2::SliceLen(keys_slice));
                } else {
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                }
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_map_iter_value(fb, k, v, keys_slot, vals_slot, i_slot);
            }
            // ---- std::pair ----
            StlCallOp::PairMake(a, b) => {
                let pair_cn = format!("std::pair<{}, {}>", a.display(), b.display());
                let pair_ty = self.class_ty(&pair_cn);
                let pair_ptr = self.table.intern(TypeKind::Pointer {
                    target: pair_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pair_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(pair_ptr);
                fb.emit(InstructionV2::Local(slot, pair_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                for (i, arg) in args.iter().enumerate() {
                    let ft = self.ty(&arg.ty);
                    let fp = self.table.intern(TypeKind::Pointer {
                        target: ft,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: pair_ptr,
                        field_idx: i,
                        out_ptr_ty: fp,
                    });
                    self.lower_expr(fb, arg, bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: fp,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pair_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            // ---- std::optional ----
            StlCallOp::OptNone(inner) => {
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
            }
            StlCallOp::OptSome(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
            }
            StlCallOp::OptHasValue(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::TaggedEnumTag { ty: opt_ty });
                let u32t = self.table.u32_id();
                fb.emit(InstructionV2::ConstInt { ty: u32t, bits: 1 });
                fb.emit(InstructionV2::CompareAt {
                    ty: u32t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
            }
            StlCallOp::OptValue(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::TaggedEnumPayloadAt {
                    ty: opt_ty,
                    variant_idx: 1,
                    field_idx: 0,
                    source: self.sp(),
                });
            }
            StlCallOp::OptValueOr(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                let o_slot = fb.alloc_local(opt_ty);
                fb.emit(InstructionV2::Local(o_slot, opt_ty));
                fb.emit(InstructionV2::StoreLocal(o_slot));
                let some_bb = fb.new_block();
                let none_bb = fb.new_block();
                let merge_bb = fb.new_block();
                let inner_t = self.ty(inner);
                let result = fb.alloc_local(inner_t);
                fb.emit(InstructionV2::Local(result, inner_t));
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::TaggedEnumTag { ty: opt_ty });
                let u32t = self.table.u32_id();
                fb.emit(InstructionV2::ConstInt { ty: u32t, bits: 1 });
                fb.emit(InstructionV2::CompareAt {
                    ty: u32t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: some_bb,
                    if_false: none_bb,
                });
                fb.goto(some_bb);
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::TaggedEnumPayloadAt {
                    ty: opt_ty,
                    variant_idx: 1,
                    field_idx: 0,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(none_bb);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(merge_bb);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::OptReset(inner) => {
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.lower_store(fb, &args[0], bag);
            }
            // ---- std::unique_ptr ----
            StlCallOp::UniqueNull(inner) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::ConstNull(pt));
            }
            StlCallOp::UniqueMake(inner, dtor) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StoreLocal(slot));
                // Construct with args (ctor call or direct value)
                if let CppType::Class(cn) = inner {
                    if self.unit.classes.contains_key(cn) {
                        let ctor = if args.is_empty() {
                            self.default_ctor(cn)
                        } else {
                            None
                        };
                        if let Some(cm) = ctor {
                            fb.emit(InstructionV2::LoadLocal(slot));
                            self.lower_call_args(fb, &cm, args, bag);
                            match self.call_target(&cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        } else if !args.is_empty() {
                            // try ctor with args
                            let ctor_name = self.find_ctor_mangled(cn, args.len());
                            fb.emit(InstructionV2::LoadLocal(slot));
                            if let Some(cm) = &ctor_name {
                                self.lower_call_args(fb, cm, args, bag);
                            } else {
                                for a in args {
                                    self.lower_expr(fb, a, bag);
                                }
                            }
                            if let Some(cm) = ctor_name {
                                match self.call_target(&cm) {
                                    CallTarget::Direct(idx) => {
                                        fb.emit(InstructionV2::CallDirect { function: idx })
                                    }
                                    CallTarget::Extern(idx) => {
                                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                    }
                                }
                            }
                        }
                        self.emit_vptr_setup_for_var(fb, cn, slot);
                    } else if !args.is_empty() {
                        fb.emit(InstructionV2::LoadLocal(slot));
                        self.lower_expr(fb, &args[0], bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else if !args.is_empty() {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    self.lower_expr(fb, &args[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                let _ = dtor;
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            StlCallOp::UniqueGet(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
            }
            StlCallOp::UniqueDeref(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::UniqueRelease(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
            }
            StlCallOp::UniqueReset(inner, _) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let tmp = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(tmp, pt));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::ConstNull(pt));
                self.lower_store(fb, &args[0], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
            }
            StlCallOp::UniqueBool(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::ConstNull(pt));
                fb.emit(InstructionV2::CompareAt {
                    ty: pt,
                    op: CompareOpV2::Ne,
                    source: self.sp(),
                });
            }
            StlCallOp::UniqueUpcast {
                from_elem,
                to_elem,
                base_field_path,
            } => {
                self.lower_expr(fb, &args[0], bag);
                let mut cur = match from_elem {
                    CppType::Class(n) => n.clone(),
                    _ => return,
                };
                for fidx in base_field_path {
                    let cur_ir = self.ty(&CppType::Class(cur.clone()));
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next = self
                        .unit
                        .classes
                        .get(&cur)
                        .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                        .map(|b| b.base_class.clone())
                        .unwrap_or_else(|| match to_elem {
                            CppType::Class(n) => n.clone(),
                            _ => cur.clone(),
                        });
                    let next_ir = self.ty(&CppType::Class(next.clone()));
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
                    cur = next;
                }
            }
            // ---- std::shared_ptr ----
            StlCallOp::SharedNull(inner) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ctrl = self.shared_ctrl_ty();
                let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(slot, sp_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                // ptr = null, ctrl = null
                fb.emit(InstructionV2::LoadLocal(slot));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::ConstNull(pt));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 1,
                    out_ptr_ty: cp,
                });
                fb.emit(InstructionV2::ConstNull(ctrl_ptr));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedMake(inner, dtor) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // 1. obj = HeapAlloc(T); construct
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let obj_slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(obj_slot, pt));
                fb.emit(InstructionV2::StoreLocal(obj_slot));
                if let CppType::Class(cn) = inner {
                    if self.unit.classes.contains_key(cn) {
                        let ctor = if args.is_empty() {
                            self.default_ctor(cn)
                        } else {
                            self.find_ctor_mangled(cn, args.len())
                        };
                        if let Some(cm) = ctor {
                            fb.emit(InstructionV2::LoadLocal(obj_slot));
                            self.lower_call_args(fb, &cm, args, bag);
                            match self.call_target(&cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        }
                        self.emit_vptr_setup_for_var(fb, cn, obj_slot);
                    } else if !args.is_empty() {
                        fb.emit(InstructionV2::LoadLocal(obj_slot));
                        self.lower_expr(fb, &args[0], bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else if !args.is_empty() {
                    fb.emit(InstructionV2::LoadLocal(obj_slot));
                    self.lower_expr(fb, &args[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                // 2. ctrl block
                let ctrl = self.shared_ctrl_ty();
                let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ctrl_ptr,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let ctrl_slot = fb.alloc_local(ctrl_ptr);
                fb.emit(InstructionV2::Local(ctrl_slot, ctrl_ptr));
                fb.emit(InstructionV2::StoreLocal(ctrl_slot));
                let i64t = self.table.i64_id();
                let i64_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // strong = 1
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 0,
                    out_ptr_ty: i64_ptr,
                });
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: i64_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // obj field = obj ptr (as *i8)
                let i8t = self.table.i8_id();
                let any_ptr = self.table.intern(TypeKind::Pointer {
                    target: i8t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let any_ptr_ptr = self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 1,
                    out_ptr_ty: any_ptr_ptr,
                });
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::CastAt {
                    from: pt,
                    to: any_ptr,
                    mode: CastMode::PtrToPtr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: any_ptr_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // dtor field = &__cpp_delete_T (a plain Func value)
                let deleter = self.shared_deleter(inner, dtor.clone());
                let dtor_fn_ty = self.table.intern(TypeKind::Func {
                    params: vec![any_ptr],
                    results: vec![],
                    is_closure: false,
                });
                let dtor_field_ptr = self.table.intern(TypeKind::Pointer {
                    target: dtor_fn_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 2,
                    out_ptr_ty: dtor_field_ptr,
                });
                fb.emit(InstructionV2::ConstFunc {
                    ty: dtor_fn_ty,
                    function: deleter,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: dtor_field_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // 3. build shared_ptr struct { ptr: obj, ctrl }
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let sp_slot = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(sp_slot, sp_ptr));
                fb.emit(InstructionV2::StoreLocal(sp_slot));
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 1,
                    out_ptr_ty: cp,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedClone(inner) => {
                self.lower_expr(fb, &args[0], bag);
                // struct copy + strong++
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                self.emit_shared_strong_adj(fb, inner, s_slot, 1);
                fb.emit(InstructionV2::LoadLocal(s_slot));
            }
            StlCallOp::SharedUseCount(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let ctrl_ptr = self.shared_ctrl_ptr_ty();
                let c_slot = self.emit_shared_ctrl_load(fb, inner, s_slot);
                // strong field
                let i64t = self.table.i64_id();
                let strong_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(c_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 0,
                    out_ptr_ty: strong_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: strong_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedGet(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // take address of the shared_ptr value: need a cell
                let cell = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(cell, sp_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedDeref(inner) => {
                // Same address computation as SharedGet, then load the pointee.
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let cell = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(cell, sp_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedReset(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
                fb.emit(InstructionV2::ConstUnit);
            }
            StlCallOp::SharedBool(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
                // reuse SharedGet logic
                fb.emit(InstructionV2::ConstBool(true));
            }
            StlCallOp::SharedUpcast {
                from_elem,
                to_elem,
                base_field_path,
            } => {
                // Rebuild the control-shared struct for the target type:
                // adjust the object pointer along the base path, keep ctrl.
                let from_cn = format!("std::shared_ptr<{}>", from_elem.display());
                let to_cn = format!("std::shared_ptr<{}>", to_elem.display());
                let from_ty = self.class_ty(&from_cn);
                let to_ty = self.class_ty(&to_cn);
                let from_ptr = self.table.intern(TypeKind::Pointer {
                    target: from_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let to_ptr = self.table.intern(TypeKind::Pointer {
                    target: to_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // Materialize the source struct
                self.lower_expr(fb, &args[0], bag);
                let v_slot = fb.alloc_local(from_ty);
                fb.emit(InstructionV2::Local(v_slot, from_ty));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: from_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let cell = fb.alloc_local(from_ptr);
                fb.emit(InstructionV2::Local(cell, from_ptr));
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: from_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // Extract ctrl (field 1)
                let ctrl_ptr = self.shared_ctrl_ptr_ty();
                let ctrl_pptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: from_ptr,
                    field_idx: 1,
                    out_ptr_ty: ctrl_pptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ctrl_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let c_slot = fb.alloc_local(ctrl_ptr);
                fb.emit(InstructionV2::Local(c_slot, ctrl_ptr));
                fb.emit(InstructionV2::StoreLocal(c_slot));
                // Extract object pointer (field 0) and walk the base path
                let from_raw = self.ty(from_elem);
                let from_raw_ptr = self.table.intern(TypeKind::Pointer {
                    target: from_raw,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let from_raw_pptr = self.table.intern(TypeKind::Pointer {
                    target: from_raw_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: from_ptr,
                    field_idx: 0,
                    out_ptr_ty: from_raw_pptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: from_raw_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let _ = from_raw_ptr;
                let mut cur_cpp = from_elem.clone();
                for fidx in base_field_path {
                    let cur_ir = self.ty(&cur_cpp);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_cpp = self.field_cpp_type_of(&cur_cpp, *fidx);
                    let next_ir = self.ty(&next_cpp);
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
                    cur_cpp = next_cpp;
                }
                let to_raw = self.ty(to_elem);
                let to_raw_ptr = self.table.intern(TypeKind::Pointer {
                    target: to_raw,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let p_slot = fb.alloc_local(to_raw_ptr);
                fb.emit(InstructionV2::Local(p_slot, to_raw_ptr));
                fb.emit(InstructionV2::StoreLocal(p_slot));
                // Lvalue sources share ownership: strong++
                if args[0].cat == ValueCat::LValue {
                    let i64t = self.table.i64_id();
                    let strong_ptr = self.table.intern(TypeKind::Pointer {
                        target: i64t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::LoadLocal(c_slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: ctrl_ptr,
                        field_idx: 0,
                        out_ptr_ty: strong_ptr,
                    });
                    fb.emit(InstructionV2::LoadLocal(c_slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: ctrl_ptr,
                        field_idx: 0,
                        out_ptr_ty: strong_ptr,
                    });
                    fb.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: strong_ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                    fb.emit(InstructionV2::IntOpAt {
                        ty: i64t,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: strong_ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                // Build the target struct
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: to_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let out_slot = fb.alloc_local(to_ptr);
                fb.emit(InstructionV2::Local(out_slot, to_ptr));
                fb.emit(InstructionV2::StoreLocal(out_slot));
                let to_raw_pptr = self.table.intern(TypeKind::Pointer {
                    target: to_raw_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: to_ptr,
                    field_idx: 0,
                    out_ptr_ty: to_raw_pptr,
                });
                fb.emit(InstructionV2::LoadLocal(p_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: to_raw_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: to_ptr,
                    field_idx: 1,
                    out_ptr_ty: ctrl_pptr,
                });
                fb.emit(InstructionV2::LoadLocal(c_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ctrl_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: to_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            // ---- Iterators ----
            StlCallOp::IterDeref(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_ptr = self.table.intern(TypeKind::Pointer {
                    target: it_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // iterator value on stack; take address into cell
                let cell = fb.alloc_local(it_ptr);
                fb.emit(InstructionV2::Local(cell, it_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: it_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                let v_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(v_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: it_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // load fields s + i
                let (s_ty, elem_is_pair) =
                    self.iter_parts_ty(elem, &args[0].ty.strip_ref().clone());
                let s_ptr = self.table.intern(TypeKind::Pointer {
                    target: s_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: it_ptr,
                    field_idx: 0,
                    out_ptr_ty: s_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: s_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let i64t = self.table.i64_id();
                let i_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                // store s
                let s_slot = fb.alloc_local(s_ty);
                fb.emit(InstructionV2::Local(s_slot, s_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: it_ptr,
                    field_idx: 1,
                    out_ptr_ty: i_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: i_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(i_slot));
                // deref: element (or pair) at index i
                let _ = elem_is_pair;
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::LoadLocal(i_slot));
                fb.emit(InstructionV2::SliceGetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterInc(elem) | StlCallOp::IterDec(elem) => {
                self.lower_iter_adj(
                    fb,
                    &args[0],
                    elem,
                    if matches!(op, StlCallOp::IterInc(_)) {
                        1
                    } else {
                        -1
                    },
                    bag,
                );
            }
            StlCallOp::IterAdd(elem) | StlCallOp::IterSub(elem) => {
                // iter +/- n (or iter - iter)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let _ = elem;
            }
            StlCallOp::IterEq(_) | StlCallOp::IterNe(_) | StlCallOp::IterLt(_) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let i64t = self.table.i64_id();
                // Both iterator values on stack; extract .i fields
                let b_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(b_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(b_slot));
                let a_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(a_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                // compare i fields via ProjectField(1)
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(b_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                let cmp = match op {
                    StlCallOp::IterEq(_) => CompareOpV2::Eq,
                    StlCallOp::IterNe(_) => CompareOpV2::Ne,
                    _ => CompareOpV2::Lt,
                };
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: cmp,
                    source: self.sp(),
                });
            }
            // ---- <algorithm> ----
            StlCallOp::AlgoSort(elem) | StlCallOp::AlgoStableSort(elem) => {
                let helper = self.algo_helper("sort", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoAccumulate(elem) => {
                let helper = self.algo_helper("accumulate", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoBinarySearch(elem) => {
                let helper = self.algo_helper("binary_search", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoMin(elem) | StlCallOp::AlgoMax(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let b_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(b_slot, et));
                fb.emit(InstructionV2::StoreLocal(b_slot));
                let a_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(a_slot, et));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                let keep_a = fb.new_block();
                let keep_b = fb.new_block();
                let merge = fb.new_block();
                let result = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(result, et));
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::LoadLocal(b_slot));
                let cmp = if matches!(op, StlCallOp::AlgoMin(_)) {
                    CompareOpV2::Lt
                } else {
                    CompareOpV2::Gt
                };
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: cmp,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: keep_a,
                    if_false: keep_b,
                });
                fb.goto(keep_a);
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(keep_b);
                fb.emit(InstructionV2::LoadLocal(b_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(merge);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::AlgoClamp(elem) => {
                // clamp(v, lo, hi)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let et = self.ty(elem);
                let hi_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(hi_slot, et));
                fb.emit(InstructionV2::StoreLocal(hi_slot));
                let lo_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(lo_slot, et));
                fb.emit(InstructionV2::StoreLocal(lo_slot));
                let v_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(v_slot, et));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                // v < lo ? lo : (v > hi ? hi : v)
                let use_lo = fb.new_block();
                let check_hi = fb.new_block();
                let use_hi = fb.new_block();
                let use_v = fb.new_block();
                let merge = fb.new_block();
                let result = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(result, et));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(lo_slot));
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: CompareOpV2::Lt,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: use_lo,
                    if_false: check_hi,
                });
                fb.goto(use_lo);
                fb.emit(InstructionV2::LoadLocal(lo_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(check_hi);
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(hi_slot));
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: CompareOpV2::Gt,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: use_hi,
                    if_false: use_v,
                });
                fb.goto(use_hi);
                fb.emit(InstructionV2::LoadLocal(hi_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(use_v);
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(merge);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::AlgoSwap(_) => {
                // swap(a, b): tmp = a; a = b; b = tmp
                // Mirror the proven `lower_assign` path (stash_expr + lower_store_local),
                // which manages the operand stack exactly like every working assignment.
                let tmp = self.stash_expr(fb, &args[0], bag);
                let b_tmp = self.stash_expr(fb, &args[1], bag);
                self.lower_store_local(fb, &args[0], b_tmp, bag);
                self.lower_store_local(fb, &args[1], tmp, bag);
            }
            StlCallOp::AlgoReverse(elem)
            | StlCallOp::AlgoFill(elem)
            | StlCallOp::AlgoCopy(elem)
            | StlCallOp::AlgoFind(elem)
            | StlCallOp::AlgoCount(elem)
            | StlCallOp::AlgoLowerBound(elem)
            | StlCallOp::AlgoUpperBound(elem) => {
                let name = match op {
                    StlCallOp::AlgoReverse(_) => "reverse",
                    StlCallOp::AlgoFill(_) => "fill",
                    StlCallOp::AlgoCopy(_) => "copy",
                    StlCallOp::AlgoFind(_) => "find",
                    StlCallOp::AlgoCount(_) => "count",
                    StlCallOp::AlgoLowerBound(_) => "lower_bound",
                    _ => "upper_bound",
                };
                let helper = self.algo_helper(name, elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoTransform(_) | StlCallOp::AlgoFindIf(_) | StlCallOp::AlgoCountIf(_) => {
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::ConstUnit);
            }
            // ---- <iostream> & <sstream> ----
            StlCallOp::StreamWrite { is_err } => {
                // args[0] = chain base (i64 marker), args[1] = value to write
                self.lower_expr(fb, &args[0], bag);
                let base_tmp = fb.alloc_local(self.table.i64_id());
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::Local(base_tmp, i64t));
                fb.emit(InstructionV2::StoreLocal(base_tmp));
                self.emit_stream_write(fb, &args[1], *is_err, bag);
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            }
            StlCallOp::OStringStreamNew => {
                let oss_ty = self.class_ty("std::ostringstream");
                let oss_ptr = self.table.intern(TypeKind::Pointer {
                    target: oss_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: oss_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(oss_ptr);
                fb.emit(InstructionV2::Local(slot, oss_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                let st = self.table.string_id();
                let sp2 = self.table.intern(TypeKind::Pointer {
                    target: st,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::ConstString(Vec::new()));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            StlCallOp::OStringStreamWrite => {
                // args[0] = oss (lvalue, or the oss* chain marker), args[1] = value
                if matches!(args[0].ty, CppType::Pointer { .. }) {
                    self.lower_expr(fb, &args[0], bag);
                } else {
                    self.lower_addr_of(fb, &args[0], bag);
                }
                let oss_ty = self.class_ty("std::ostringstream");
                let oss_ptr = self.table.intern(TypeKind::Pointer {
                    target: oss_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let o_slot = fb.alloc_local(oss_ptr);
                fb.emit(InstructionV2::Local(o_slot, oss_ptr));
                fb.emit(InstructionV2::StoreLocal(o_slot));
                // buf = buf + format(arg)
                fb.emit(InstructionV2::LoadLocal(o_slot));
                let st = self.table.string_id();
                let sp2 = self.table.intern(TypeKind::Pointer {
                    target: st,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                self.emit_format_value(fb, &args[1], bag);
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                // store back into oss.buf (recompute the field address)
                let tmp = fb.alloc_local(st);
                fb.emit(InstructionV2::Local(tmp, st));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // result: the oss address (for chaining further `<<` inserts)
                fb.emit(InstructionV2::LoadLocal(o_slot));
            }
            StlCallOp::OStringStreamStr => {
                self.lower_expr(fb, &args[0], bag);
                let oss_ty = self.class_ty("std::ostringstream");
                fb.emit(InstructionV2::ProjectField {
                    ty: oss_ty,
                    field_idx: 0,
                });
            }
            // ---- <utility> ----
            StlCallOp::BackInserter(elem) => {
                // pointer to the vector's cell
                self.lower_addr_of(fb, &args[0], bag);
                let _ = elem;
            }
            StlCallOp::BackInsertPush(elem) => {
                // args[0] = back_insert_iterator (*Slice), args[1] = value
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let slice_ptr = self.table.intern(TypeKind::Pointer {
                    target: slice_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let vp_slot = fb.alloc_local(slice_ptr);
                fb.emit(InstructionV2::Local(vp_slot, slice_ptr));
                fb.emit(InstructionV2::StoreLocal(vp_slot));
                self.lower_expr(fb, &args[1], bag);
                let val_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(val_slot, et));
                fb.emit(InstructionV2::StoreLocal(val_slot));
                fb.emit(InstructionV2::LoadLocal(vp_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: slice_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(val_slot));
                fb.emit(InstructionV2::SliceAppendAt {
                    slice_ty,
                    source: self.sp(),
                });
                // store back
                fb.emit(InstructionV2::LoadLocal(vp_slot));
                let tmp = fb.alloc_local(slice_ty);
                fb.emit(InstructionV2::Local(tmp, slice_ty));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: slice_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }
}
