use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- instructions

    pub(super) fn emit_inst(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        self.cur_dbg = self
            .dbg_scope
            .and_then(|scope| span_of_inst(inst).and_then(|s| self.em.dwarf_location(s, scope)));
        // Clang requires EVERY instruction (incl. calls) inside a `!dbg` function to
        // carry a `!dbg` location. Instructions without a `SourceSpan` (e.g. CallDirect,
        // runtime glue) fall back to a line-0 location scoped to the function's
        // subprogram so `--debug` IR always validates.
        if self.cur_dbg.is_none() {
            if let Some(scope) = self.dbg_scope {
                self.cur_dbg = self.em.dwarf_location_line0(scope);
            }
        }
        match inst {
            InstructionV2::ConstUnit => {}
            InstructionV2::ConstBool(b) => {
                let ty = self.em.table.get(TypeId(1)).map(|_| TypeId(1)).unwrap();
                self.push(ty, if *b { "1".to_owned() } else { "0".to_owned() });
            }
            InstructionV2::ConstInt { ty, bits } => {
                let (w, _) = self.ctx.int_bits_signed(*ty)?;
                let masked = mask_bits(*bits, w);
                self.push(*ty, masked.to_string());
            }
            InstructionV2::ConstFloat { ty, bits } => {
                let _fty = self.llvm_ty(*ty)?;
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                self.push(*ty, float_hex_const(width, *bits));
            }
            InstructionV2::ConstComplex {
                ty,
                re_bits,
                im_bits,
            } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let re = float_hex_const(width, *re_bits);
                let im = float_hex_const(width, *im_bits);
                let ft = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let a = self.v();
                self.line(format!("{a} = insertvalue {llvm_ty} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {llvm_ty} {a}, {ft} {im}, 1"));
                self.push(*ty, b);
            }
            InstructionV2::ConstString(bytes) => {
                let id = self.em.intern_string(bytes);
                let n = bytes.len();
                let gep = self.v();
                self.line(format!(
                    "{gep} = getelementptr [{n} x i8], ptr @\"str{id}\", i64 0, i64 0"
                ));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64}} undef, ptr {gep}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, i64}} {a}, i64 {n}, 1"));
                let str_ty = self.find_type_id(TypeKind::String)?;
                self.push(str_ty, b);
            }
            InstructionV2::ConstNull(ty) => {
                // LLVM `null` is only valid for pointer-typed values; aggregate
                // nulls (closures, strings, slices) lower to `zeroinitializer`.
                let is_ptr = matches!(
                    self.ctx.kind(*ty)?,
                    TypeKind::Pointer { .. }
                        | TypeKind::Func {
                            is_closure: false,
                            ..
                        }
                );
                self.push(
                    *ty,
                    if is_ptr {
                        "null".to_owned()
                    } else {
                        "zeroinitializer".to_owned()
                    },
                );
            }
            InstructionV2::ConstFunc { ty, function } => {
                // `ConstFunc` with a closure-capable Func TypeId is rejected by
                // `verify_ir_v2`; only plain function pointers reach codegen.
                let name = self.fn_ref_name(*function);
                debug_assert!(matches!(
                    self.em.table.get(self.em.table.unwrap_named(*ty)),
                    Some(TypeKind::Func {
                        is_closure: false,
                        ..
                    })
                ));
                self.fn_val_to_idx.insert(name.clone(), *function);
                self.push(*ty, name.clone());
            }
            InstructionV2::ZeroInit(ty) => {
                let llvm_ty = self.llvm_ty(*ty)?;
                self.push(*ty, "zeroinitializer".to_owned());
                let _ = llvm_ty;
            }
            InstructionV2::Local(..) => {}
            InstructionV2::LoadLocal(slot) => {
                let (ty, ptr) =
                    self.locals
                        .get(*slot)
                        .and_then(|l| l.clone())
                        .ok_or_else(|| {
                            native_codegen_error("E-IR-LOCAL", "local slot not declared", "")
                        })?;
                let llvm_ty = self.llvm_ty(ty)?;
                let align = self.ctx.align_of(ty);
                let v = self.v();
                self.line(format!("{v} = load {llvm_ty}, ptr {ptr}, align {align}"));
                // Propagate any recorded fn index from the local slot to the new SSA value.
                if let Some(&fidx) = self.fn_slot_to_idx.get(slot) {
                    self.fn_val_to_idx.insert(v.clone(), fidx);
                }
                self.push(ty, v);
            }
            InstructionV2::StoreLocal(slot) => {
                let (ty, val) = self.pop()?;
                let (lty, ptr) =
                    self.locals
                        .get(*slot)
                        .and_then(|l| l.clone())
                        .ok_or_else(|| {
                            native_codegen_error("E-IR-LOCAL", "local slot not declared", "")
                        })?;
                debug_assert_eq!(
                    ty, lty,
                    "StoreLocal slot {slot} type mismatch in fn `{}`",
                    self.ir.functions[self.fn_idx].name
                );
                // Record any fn index carried by the stored value onto the slot.
                if let Some(&fidx) = self.fn_val_to_idx.get(&val) {
                    self.fn_slot_to_idx.insert(*slot, fidx);
                } else {
                    self.fn_slot_to_idx.remove(slot);
                }
                let llvm_ty = self.llvm_ty(lty)?;
                let align = self.ctx.align_of(lty);
                self.line(format!("store {llvm_ty} {val}, ptr {ptr}, align {align}"));
            }
            InstructionV2::Drop => {
                let _ = self.pop()?;
            }
            InstructionV2::MakeArray { ty, len } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let mut elems = Vec::with_capacity(*len as usize);
                for _ in 0..*len {
                    elems.push(self.pop()?);
                }
                elems.reverse();
                let mut cur = "undef".to_owned();
                for (i, (ety, ev)) in elems.iter().enumerate() {
                    let elt = self.llvm_ty(*ety)?;
                    let n = self.v();
                    self.line(format!(
                        "{n} = insertvalue {llvm_ty} {cur}, {elt} {ev}, {i}"
                    ));
                    cur = n;
                }
                self.push(*ty, cur);
            }
            InstructionV2::MakeStruct { ty } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let has_bf = fields.iter().any(|f| f.bitfield.is_some());
                if has_bf {
                    // Byte-array representation: spill field values at byte offsets.
                    let size = self.ctx.size_of(*ty);
                    let slot = self.v();
                    self.line(format!("{slot} = alloca [{size} x i8], align 8"));
                    self.line(format!(
                        "store [{size} x i8] zeroinitializer, ptr {slot}, align 8"
                    ));
                    let mut vals = Vec::with_capacity(fields.len());
                    for _ in &fields {
                        vals.push(self.pop()?);
                    }
                    vals.reverse();
                    for (f, (vty, vv)) in fields.iter().zip(vals) {
                        self.store_struct_field_bytes(*ty, &slot, f, vty, &vv)?;
                    }
                    let r = self.v();
                    self.line(format!("{r} = load [{size} x i8], ptr {slot}, align 8"));
                    self.push(*ty, r);
                } else {
                    let mut vals = Vec::with_capacity(fields.len());
                    for _ in &fields {
                        vals.push(self.pop()?);
                    }
                    vals.reverse();
                    let mut cur = "undef".to_owned();
                    for (i, (vty, vv)) in vals.iter().enumerate() {
                        let vt = self.llvm_ty(*vty)?;
                        let n = self.v();
                        self.line(format!("{n} = insertvalue {llvm_ty} {cur}, {vt} {vv}, {i}"));
                        cur = n;
                    }
                    self.push(*ty, cur);
                }
            }
            InstructionV2::MakeUnion { ty, field_idx } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let (vty, vv) = self.pop()?;
                let _size = self.ctx.size_of(*ty);
                let slot = self.v();
                self.line(format!("{slot} = alloca {llvm_ty}, align 8"));
                self.line(format!(
                    "store {llvm_ty} zeroinitializer, ptr {slot}, align 8"
                ));
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                self.line(format!("store {vt} {vv}, ptr {slot}, align {align}"));
                let _ = field_idx;
                let r = self.v();
                self.line(format!("{r} = load {llvm_ty}, ptr {slot}, align 8"));
                self.push(*ty, r);
            }
            InstructionV2::IndexArrayAt { ty, source: _ } => {
                let (idx_ty, idx) = self.pop()?;
                let (_, arr) = self.pop()?;
                let (elem, len) = match self.ctx.kind(*ty)? {
                    TypeKind::Array { elem, len } => (*elem, *len),
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(elem)?;
                let idx64 = self.widen_i64(idx_ty, &idx)?;
                if self.em.opts.safety_checks {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult i64 {idx64}, {len}"));
                    self.guard(c, "utiny_rt_trap_bounds");
                }
                let arr_llvm = self.llvm_ty(*ty)?;
                let slot = self.spill(*ty, &arr)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {arr_llvm}, ptr {slot}, i64 0, i64 {idx64}"
                ));
                let r = self.v();
                let align = self.ctx.align_of(elem);
                self.line(format!("{r} = load {elem_llvm}, ptr {g}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::SetArrayElemAt { ty, source: _ } => {
                let (vty, val) = self.pop()?;
                let (idx_ty, idx) = self.pop()?;
                let (_, arr) = self.pop()?;
                let (elem, len) = match self.ctx.kind(*ty)? {
                    TypeKind::Array { elem, len } => (*elem, *len),
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let idx64 = self.widen_i64(idx_ty, &idx)?;
                if self.em.opts.safety_checks {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult i64 {idx64}, {len}"));
                    self.guard(c, "utiny_rt_trap_bounds");
                }
                let arr_llvm = self.llvm_ty(*ty)?;
                let slot = self.spill(*ty, &arr)?;
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {arr_llvm}, ptr {slot}, i64 0, i64 {idx64}"
                ));
                let align = self.ctx.align_of(elem);
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
                let r = self.v();
                self.line(format!("{r} = load {arr_llvm}, ptr {slot}, align 8"));
                self.push(*ty, r);
            }
            InstructionV2::ProjectField { ty, field_idx } => {
                let (_, st) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                if fields.iter().any(|x| x.bitfield.is_some()) {
                    let slot = self.spill(*ty, &st)?;
                    let v = self.load_struct_field_bytes(*ty, &slot, f)?;
                    self.push(f.ty, v);
                } else {
                    let st_llvm = self.llvm_ty(*ty)?;
                    let r = self.v();
                    self.line(format!("{r} = extractvalue {st_llvm} {st}, {field_idx}"));
                    self.push(f.ty, r);
                }
            }
            InstructionV2::SetField { ty, field_idx } => {
                let (vty, val) = self.pop()?;
                let (_, st) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                debug_assert_eq!(vty, f.ty);
                if fields.iter().any(|x| x.bitfield.is_some()) {
                    let slot = self.spill(*ty, &st)?;
                    self.store_struct_field_bytes(*ty, &slot, f, vty, &val)?;
                    let size = self.ctx.size_of(*ty);
                    let r = self.v();
                    self.line(format!("{r} = load [{size} x i8], ptr {slot}, align 8"));
                    self.push(*ty, r);
                } else {
                    let st_llvm = self.llvm_ty(*ty)?;
                    let vt = self.llvm_ty(vty)?;
                    let r = self.v();
                    self.line(format!(
                        "{r} = insertvalue {st_llvm} {st}, {vt} {val}, {field_idx}"
                    ));
                    self.push(*ty, r);
                }
            }
            InstructionV2::ReadUnionFieldAt { ty, field_idx, .. } => {
                let (_, u) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Union { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                let slot = self.spill(*ty, &u)?;
                let ft = self.llvm_ty(f.ty)?;
                let align = self.ctx.align_of(f.ty);
                let r = self.v();
                self.line(format!("{r} = load {ft}, ptr {slot}, align {align}"));
                self.push(f.ty, r);
            }
            InstructionV2::WriteUnionFieldAt { ty, field_idx, .. } => {
                let (vty, val) = self.pop()?;
                let (_, u) = self.pop()?;
                let slot = self.spill(*ty, &u)?;
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                self.line(format!("store {vt} {val}, ptr {slot}, align {align}"));
                let u_llvm = self.llvm_ty(*ty)?;
                let r = self.v();
                self.line(format!("{r} = load {u_llvm}, ptr {slot}, align 8"));
                let _ = field_idx;
                self.push(*ty, r);
            }
            InstructionV2::WrapNamed { to, .. } => {
                let (vty, v) = self.pop()?;
                self.push(*to, v);
                let _ = vty;
            }
            InstructionV2::UnwrapNamed { to, .. } => {
                let (vty, v) = self.pop()?;
                self.push(*to, v);
                let _ = vty;
            }
            InstructionV2::StackAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let esize = self.ctx.size_of(target);
                let slot = self.v();
                let total_bytes = if *count_on_stack {
                    let (cty, cv) = self.pop()?;
                    let c64 = self.widen_i64(cty, &cv)?;
                    self.line(format!(
                        "{slot} = alloca {elem_llvm}, i64 {c64}, align {align}"
                    ));
                    let m = self.v();
                    self.line(format!("{m} = mul i64 {c64}, {esize}"));
                    m
                } else {
                    self.line(format!("{slot} = alloca {elem_llvm}, align {align}"));
                    format!("{esize}")
                };
                // VM contract: all allocations are zero-initialized
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!(
                    "call ptr @memset(ptr {slot}, i32 0, i64 {total_bytes})"
                ));
                self.push(*ptr_ty, slot);
            }
            InstructionV2::HeapAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(target);
                let total = if *count_on_stack {
                    let (cty, cv) = self.pop()?;
                    let c64 = self.widen_i64(cty, &cv)?;
                    let m = self.v();
                    self.line(format!("{m} = mul i64 {c64}, {esize}"));
                    m
                } else {
                    format!("{esize}")
                };
                self.em.decl_malloc();
                let sz = self.v();
                self.line(format!(
                    "{sz} = call i64 @llvm.umax.i64(i64 {total}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                // VM contract: all allocations are zero-initialized
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!("call ptr @memset(ptr {p}, i32 0, i64 {sz})"));
                self.push(*ptr_ty, p);
            }
            InstructionV2::HeapFreeAt { .. } => {
                let (_, p) = self.pop()?;
                self.em.decl("declare void @free(ptr)");
                self.line(format!("call void @free(ptr {p})"));
            }
            InstructionV2::MarkReadonly { .. } => {
                // Pops the pointer from the operand stack (matches VM semantics);
                // read-only tracking is a VM-memory-model concern, a native no-op.
                let _ = self.pop()?;
            }
            InstructionV2::LoadPtrAt {
                ptr_ty,
                volatile,
                atomic,
                source: _,
            } => {
                let (_, p) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                if self.em.opts.safety_checks {
                    self.null_guard(&p);
                }
                let t_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let r = self.v();
                if *atomic {
                    self.line(format!(
                        "{r} = load atomic {t_llvm}, ptr {p} monotonic, align {align}"
                    ));
                } else if *volatile {
                    self.line(format!(
                        "{r} = load volatile {t_llvm}, ptr {p}, align {align}"
                    ));
                } else {
                    self.line(format!("{r} = load {t_llvm}, ptr {p}, align {align}"));
                }
                self.push(target, r);
            }
            InstructionV2::StorePtrAt {
                ptr_ty,
                volatile,
                atomic,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (_, p) = self.pop()?;
                if self.em.opts.safety_checks {
                    self.null_guard(&p);
                }
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                if *atomic {
                    self.line(format!(
                        "store atomic {vt} {val}, ptr {p} monotonic, align {align}"
                    ));
                } else if *volatile {
                    self.line(format!("store volatile {vt} {val}, ptr {p}, align {align}"));
                } else {
                    self.line(format!("store {vt} {val}, ptr {p}, align {align}"));
                }
                let _ = ptr_ty;
            }
            InstructionV2::PtrAddAt { ptr_ty, .. } => {
                let (ity, iv) = self.pop()?;
                let (_, p) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let t_llvm = self.llvm_ty(target)?;
                let i64v = self.widen_i64(ity, &iv)?;
                let r = self.v();
                self.line(format!("{r} = getelementptr {t_llvm}, ptr {p}, i64 {i64v}"));
                self.push(*ptr_ty, r);
            }
            InstructionV2::PtrDiffAt { ptr_ty, .. } => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(target).max(1);
                let ia = self.v();
                self.line(format!("{ia} = ptrtoint ptr {a} to i64"));
                let ib = self.v();
                self.line(format!("{ib} = ptrtoint ptr {b} to i64"));
                let d = self.v();
                self.line(format!("{d} = sub i64 {ia}, {ib}"));
                let q = self.v();
                self.line(format!("{q} = sdiv exact i64 {d}, {esize}"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, q);
            }
            InstructionV2::FieldPtr {
                ptr_ty,
                field_idx,
                out_ptr_ty,
            } => {
                let (_, p) = self.pop()?;
                let pointee = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let byte_offset = match self.ctx.kind(pointee)? {
                    TypeKind::Struct { fields, .. } => fields[*field_idx].byte_offset,
                    TypeKind::Union { .. } => 0,
                    _ => unreachable!(),
                };
                let g = self.gep_byte_offset(&p, byte_offset);
                self.push(*out_ptr_ty, g);
            }
            InstructionV2::SliceMakeAt {
                slice_ty,
                has_cap,
                source: _,
            } => {
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let cap_v = if *has_cap {
                    let (cty, cv) = self.pop()?;
                    Some(self.widen_i64(cty, &cv)?)
                } else {
                    None
                };
                let (lty, lv) = self.pop()?;
                let len64 = self.widen_i64(lty, &lv)?;
                let cap64 = cap_v.unwrap_or_else(|| len64.clone());
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {len64}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp sge i64 {cap64}, {len64}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_slice");
                }
                let esize = self.ctx.size_of(elem).max(1);
                self.em.decl_malloc();
                let bytes = self.v();
                self.line(format!("{bytes} = mul i64 {cap64}, {esize}"));
                let sz = self.v();
                self.line(format!(
                    "{sz} = call i64 @llvm.umax.i64(i64 {bytes}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!("call ptr @memset(ptr {p}, i32 0, i64 {sz})"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {p}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len64}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {cap64}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceSubAt {
                slice_ty,
                has_max,
                source: _,
            } => {
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let max_v = if *has_max {
                    let (mty, mv) = self.pop()?;
                    Some(self.widen_i64(mty, &mv)?)
                } else {
                    None
                };
                let (hty, hv) = self.pop()?;
                let high = self.widen_i64(hty, &hv)?;
                let (lty, lv) = self.pop()?;
                let low = self.widen_i64(lty, &lv)?;
                let (_, s) = self.pop()?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let scap = self.v();
                self.line(format!("{scap} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let max = max_v.unwrap_or_else(|| scap.clone());
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {low}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp sge i64 {high}, {low}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = icmp sge i64 {max}, {high}"));
                    let c4 = self.v();
                    self.line(format!("{c4} = icmp sge i64 {scap}, {max}"));
                    let a1 = self.v();
                    self.line(format!("{a1} = and i1 {c1}, {c2}"));
                    let a2 = self.v();
                    self.line(format!("{a2} = and i1 {c3}, {c4}"));
                    let a3 = self.v();
                    self.line(format!("{a3} = and i1 {a1}, {a2}"));
                    self.guard(a3, "utiny_rt_trap_slice");
                }
                let esize = self.ctx.size_of(elem).max(1);
                let off = self.v();
                self.line(format!("{off} = mul i64 {low}, {esize}"));
                let np = self.v();
                self.line(format!("{np} = getelementptr i8, ptr {sp}, i64 {off}"));
                let nl = self.v();
                self.line(format!("{nl} = sub i64 {high}, {low}"));
                let nc = self.v();
                self.line(format!("{nc} = sub i64 {max}, {low}"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {np}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {nl}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {nc}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceLen(ty) => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = ty;
            }
            InstructionV2::SliceCap(ty) => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = ty;
            }
            InstructionV2::SliceGetAt {
                slice_ty,
                source: _,
            } => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_bounds");
                }
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {sp}, i64 {idx}"
                ));
                let align = self.ctx.align_of(elem);
                let r = self.v();
                self.line(format!("{r} = load {elem_llvm}, ptr {g}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::SliceSetAt {
                slice_ty,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_bounds");
                }
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {sp}, i64 {idx}"
                ));
                let align = self.ctx.align_of(elem);
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
            }
            InstructionV2::SliceAppendAt {
                slice_ty,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let esize = self.ctx.size_of(elem).max(1);
                let elem_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                let sc = self.v();
                self.line(format!("{sc} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let need = self.v();
                self.line(format!("{need} = icmp ule i64 {sl}, {sc}"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {sp}, null"));
                let grow = self.v();
                self.line(format!("{grow} = or i1 {isnull}, {need}"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {grow}, label %grow{n}, label %keep{n}"));
                let _ = writeln!(self.out, "grow{n}:");
                let nc = self.v();
                self.line(format!("{nc} = mul i64 {sc}, 2"));
                let nc2 = self.v();
                self.line(format!("{nc2} = call i64 @llvm.umax.i64(i64 {nc}, i64 1)"));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let nbytes = self.v();
                self.line(format!("{nbytes} = mul i64 {nc2}, {esize}"));
                self.em.decl("declare ptr @realloc(ptr, i64)");
                let npp = self.v();
                self.line(format!("{npp} = call ptr @realloc(ptr {sp}, i64 {nbytes})"));
                self.line(format!("br label %merge{n}"));
                let _ = writeln!(self.out, "keep{n}:");
                self.line(format!("br label %merge{n}"));
                let _ = writeln!(self.out, "merge{n}:");
                let fp = self.v();
                self.line(format!(
                    "{fp} = phi ptr [ {npp}, %grow{n} ], [ {sp}, %keep{n} ]"
                ));
                let fc = self.v();
                self.line(format!(
                    "{fc} = phi i64 [ {nc2}, %grow{n} ], [ {sc}, %keep{n} ]"
                ));
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {fp}, i64 {sl}"
                ));
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
                let nl = self.v();
                self.line(format!("{nl} = add i64 {sl}, 1"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {fp}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {nl}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {fc}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceCopyAt {
                slice_ty,
                source: _,
            } => {
                let (_, src) = self.pop()?;
                let (_, dst) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(elem).max(1);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {src}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {src}, 1"));
                let dp = self.v();
                self.line(format!("{dp} = extractvalue {{ptr, i64, i64}} {dst}, 0"));
                let dl = self.v();
                self.line(format!("{dl} = extractvalue {{ptr, i64, i64}} {dst}, 1"));
                let mn = self.v();
                self.line(format!(
                    "{mn} = call i64 @llvm.umin.i64(i64 {dl}, i64 {sl})"
                ));
                self.em.decl("declare i64 @llvm.umin.i64(i64, i64)");
                let nb = self.v();
                self.line(format!("{nb} = mul i64 {mn}, {esize}"));
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                self.line(format!("call ptr @memcpy(ptr {dp}, ptr {sp}, i64 {nb})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, mn);
            }
            InstructionV2::SliceFromArrayPtr {
                slice_ty,
                array_ptr_ty,
            } => {
                let (_, p) = self.pop()?;
                let target = self.ctx.resolved(*array_ptr_ty);
                let len = match self.ctx.kind(target)? {
                    TypeKind::Pointer { target, .. } => {
                        let t = self.ctx.resolved(*target);
                        match self.ctx.kind(t)? {
                            TypeKind::Array { len, .. } => *len,
                            _ => unreachable!(),
                        }
                    }
                    _ => unreachable!(),
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {p}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {len}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::StringLen => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64}} {s}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::StringIndexAt { source: _ } => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_bounds");
                }
                let g = self.v();
                self.line(format!("{g} = getelementptr i8, ptr {sp}, i64 {idx}"));
                let r = self.v();
                self.line(format!("{r} = load i8, ptr {g}, align 1"));
                let u8_ty = self.find_int_ty(IntWidth::I8, false)?;
                self.push(u8_ty, r);
            }
            InstructionV2::StringSliceAt { source: _ } => {
                let (hty, hv) = self.pop()?;
                let high = self.widen_i64(hty, &hv)?;
                let (lty, lv) = self.pop()?;
                let low = self.widen_i64(lty, &lv)?;
                let (sty, s) = self.pop()?;
                self.rt_str_fn(
                    "utiny_str_slice",
                    "{ptr, i64}",
                    &["{ptr, i64}", "i64", "i64"],
                );
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_str_slice({{ptr, i64}} {s}, i64 {low}, i64 {high})"
                ));
                self.push(sty, r);
            }
            InstructionV2::StringConcatAt { source: _ } => {
                let (_, b) = self.pop()?;
                let (sty, a) = self.pop()?;
                self.rt_str_fn(
                    "utiny_str_concat",
                    "{ptr, i64}",
                    &["{ptr, i64}", "{ptr, i64}"],
                );
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_str_concat({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                ));
                self.push(sty, r);
            }
            InstructionV2::IntOpAt {
                ty,
                op,
                overflow,
                source,
            } => {
                self.emit_int_op(*ty, *op, *overflow, source)?;
            }
            InstructionV2::FloatOpAt { ty, op, .. } => {
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let ft = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                match op {
                    FloatOp::Neg => {
                        let (_, a) = self.pop()?;
                        let r = self.v();
                        self.line(format!("{r} = fneg {ft} {a}"));
                        self.push(*ty, r);
                    }
                    _ => {
                        let (_, b) = self.pop()?;
                        let (_, a) = self.pop()?;
                        let name = match op {
                            FloatOp::Add => "fadd",
                            FloatOp::Sub => "fsub",
                            FloatOp::Mul => "fmul",
                            FloatOp::Div => "fdiv",
                            FloatOp::Neg => unreachable!(),
                        };
                        let r = self.v();
                        self.line(format!("{r} = {name} {ft} {a}, {b}"));
                        let c = self.canon_nan(&r, width);
                        self.push(*ty, c);
                    }
                }
            }
            InstructionV2::ComplexOpAt { ty, op, .. } => {
                self.emit_complex_op(*ty, *op)?;
            }
            InstructionV2::CompareAt { ty, op, .. } => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let resolved = self.ctx.resolved(*ty);
                let r = self.v();
                match self.ctx.kind(resolved)? {
                    TypeKind::Interface { .. } => {
                        // Interface equality (`vm_values_equal` parity, Phase 1 M3-d):
                        // both-nil → true; exactly-one-nil → false; both non-nil →
                        // structural deep equality of payloads via the per-type
                        // `__eq_<N>` family dispatched by `utiny_iface_deep_eq`.
                        match op {
                            CompareOpV2::Eq | CompareOpV2::Ne => {
                                let h1 = self.v();
                                self.line(format!("{h1} = extractvalue {{ptr, ptr}} {a}, 0"));
                                let p1 = self.v();
                                self.line(format!("{p1} = extractvalue {{ptr, ptr}} {a}, 1"));
                                let h2 = self.v();
                                self.line(format!("{h2} = extractvalue {{ptr, ptr}} {b}, 0"));
                                let p2 = self.v();
                                self.line(format!("{p2} = extractvalue {{ptr, ptr}} {b}, 1"));
                                let hn1 = self.v();
                                self.line(format!("{hn1} = icmp eq ptr {h1}, null"));
                                let hn2 = self.v();
                                self.line(format!("{hn2} = icmp eq ptr {h2}, null"));
                                let both_nil = self.v();
                                self.line(format!("{both_nil} = and i1 {hn1}, {hn2}"));
                                let one_nil = self.v();
                                self.line(format!("{one_nil} = xor i1 {hn1}, {hn2}"));
                                let not_one = self.v();
                                self.line(format!("{not_one} = xor i1 {one_nil}, 1"));
                                // `@utiny_iface_deep_eq` is defined module-locally in
                                // `emit_itables`; a bare forward `call` suffices (no
                                // `declare`, which would collide with the `define`).
                                let call = self.v();
                                self.line(format!(
                                    "{call} = call i1 @utiny_iface_deep_eq(ptr {h1}, ptr {p1}, ptr {h2}, ptr {p2})"
                                ));
                                let deep = self.v();
                                self.line(format!("{deep} = and i1 {not_one}, {call}"));
                                let eq = self.v();
                                self.line(format!("{eq} = or i1 {both_nil}, {deep}"));
                                if matches!(op, CompareOpV2::Ne) {
                                    self.line(format!("{r} = xor i1 {eq}, 1"));
                                } else {
                                    self.line(format!("{r} = and i1 {eq}, 1"));
                                }
                            }
                            _ => {
                                return Err(native_codegen_error(
                                    "E-NATIVE-UNSUPPORTED-INST",
                                    "ordered comparison on interface values is not supported",
                                    "Go forbids ordering on interface types",
                                ));
                            }
                        }
                    }
                    TypeKind::String => {
                        // deterministic byte-wise string comparison via rt_core
                        match op {
                            CompareOpV2::Eq | CompareOpV2::Ne => {
                                self.rt_str_fn("utiny_str_eq", "i8", &["{ptr, i64}", "{ptr, i64}"]);
                                let c = self.v();
                                self.line(format!(
                                    "{c} = call i8 @utiny_str_eq({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                                ));
                                let e = self.v();
                                self.line(format!("{e} = icmp ne i8 {c}, 0"));
                                if matches!(op, CompareOpV2::Ne) {
                                    self.line(format!("{r} = xor i1 {e}, 1"));
                                } else {
                                    self.line(format!("{r} = and i1 {e}, 1"));
                                }
                            }
                            _ => {
                                self.rt_str_fn(
                                    "utiny_str_cmp",
                                    "i32",
                                    &["{ptr, i64}", "{ptr, i64}"],
                                );
                                let c = self.v();
                                self.line(format!(
                                    "{c} = call i32 @utiny_str_cmp({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                                ));
                                let pred = match op {
                                    CompareOpV2::Lt => "slt",
                                    CompareOpV2::Le => "sle",
                                    CompareOpV2::Gt => "sgt",
                                    CompareOpV2::Ge => "sge",
                                    _ => unreachable!(),
                                };
                                self.line(format!("{r} = icmp {pred} i32 {c}, 0"));
                            }
                        }
                    }
                    TypeKind::Float { width } => {
                        let ft = match width {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let pred = match op {
                            CompareOpV2::Eq => "oeq",
                            CompareOpV2::Ne => "one",
                            CompareOpV2::Lt => "olt",
                            CompareOpV2::Le => "ole",
                            CompareOpV2::Gt => "ogt",
                            CompareOpV2::Ge => "oge",
                        };
                        self.line(format!("{r} = fcmp {pred} {ft} {a}, {b}"));
                    }
                    TypeKind::Pointer { .. } | TypeKind::Func { .. } => {
                        // VM `ptr_diff_bytes` parity: ordered pointer comparison uses the
                        // byte-address ordering (`icmp ult/ule/ugt/uge`). For pointers into
                        // the same allocation this matches the VM's signed offset diff; the
                        // C standard leaves cross-object ordering unspecified, and the VM's
                        // global address order is what the deterministic oracle observes.
                        let pred = match op {
                            CompareOpV2::Eq => "eq",
                            CompareOpV2::Ne => "ne",
                            CompareOpV2::Lt => "ult",
                            CompareOpV2::Le => "ule",
                            CompareOpV2::Gt => "ugt",
                            CompareOpV2::Ge => "uge",
                        };
                        let pt = self.llvm_ty(resolved)?;
                        // A literal `0` null-pointer constant must be `null`, not the
                        // integer `0`, or LLVM rejects `icmp ... ptr X, 0`.
                        let a_n = if a == "0" { "null" } else { &a };
                        let b_n = if b == "0" { "null" } else { &b };
                        self.line(format!("{r} = icmp {pred} {pt} {a_n}, {b_n}"));
                    }
                    _ => {
                        let (_, signed) = self.ctx.int_bits_signed(resolved)?;
                        let it = self.llvm_ty(resolved)?;
                        let pred = match (op, signed) {
                            (CompareOpV2::Eq, _) => "eq".to_owned(),
                            (CompareOpV2::Ne, _) => "ne".to_owned(),
                            (CompareOpV2::Lt, true) => "slt".to_owned(),
                            (CompareOpV2::Le, true) => "sle".to_owned(),
                            (CompareOpV2::Gt, true) => "sgt".to_owned(),
                            (CompareOpV2::Ge, true) => "sge".to_owned(),
                            (CompareOpV2::Lt, false) => "ult".to_owned(),
                            (CompareOpV2::Le, false) => "ule".to_owned(),
                            (CompareOpV2::Gt, false) => "ugt".to_owned(),
                            (CompareOpV2::Ge, false) => "uge".to_owned(),
                        };
                        self.line(format!("{r} = icmp {pred} {it} {a}, {b}"));
                    }
                }
                let bool_ty = TypeId(1);
                self.push(bool_ty, r);
            }
            InstructionV2::Not => {
                let (_, a) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = xor i1 {a}, 1"));
                self.push(TypeId(1), r);
            }
            InstructionV2::CastAt {
                from,
                to,
                mode,
                source,
            } => {
                self.emit_cast(*from, *to, *mode, source)?;
            }
            InstructionV2::CallDirect { function } => {
                self.emit_call_direct(*function)?;
            }
            InstructionV2::CallIndirectAt { func_ty, source } => {
                self.emit_call_indirect(*func_ty, source)?;
            }
            InstructionV2::CallExtern { import_idx } => {
                // Standalone-module cross-module call: resolve the import to its
                // extern symbol (emitted as a `declare` at module top). Whole-program
                // emission never sees CallExtern (the linker rewrites it to CallDirect).
                let (symbol, params, results) = self
                    .em
                    .module_imports
                    .get(*import_idx)
                    .cloned()
                    .ok_or_else(|| {
                        native_codegen_error(
                            "E-NATIVE-UNSUPPORTED-INST",
                            format!("CallExtern import index {import_idx} out of range"),
                            "module imports must cover every CallExtern",
                        )
                    })?;
                let mut args = Vec::with_capacity(params.len());
                for _ in &params {
                    args.push(self.pop()?);
                }
                args.reverse();
                let ret = self.ctx.ret_ty(&results)?;
                let name = llvm_name(&symbol);
                let arg_text = args
                    .iter()
                    .map(|(t, v)| {
                        let lt = self.ctx.ty(*t);
                        lt.map(|lt| format!("{lt} {v}"))
                    })
                    .collect::<DiagnosticResult<Vec<_>>>()?
                    .join(", ");
                self.push_call_result(&ret, &results, |rcvr| {
                    if results.is_empty() {
                        format!("call void {name}({arg_text})")
                    } else {
                        format!("{rcvr} = call {ret} {name}({arg_text})")
                    }
                })?;
            }
            InstructionV2::MakeClosure {
                func_ty,
                function,
                env_ptr_ty,
            } => {
                let name = if env_ptr_ty.is_some() {
                    self.fn_ref_name(*function)
                } else if self.em.plan.trampoline.contains(function) {
                    self.fn_ref_clo_name(*function)
                } else {
                    self.fn_ref_name(*function)
                };
                let env = if env_ptr_ty.is_some() {
                    let (_, e) = self.pop()?;
                    e
                } else {
                    "null".to_owned()
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {name}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, ptr}} {a}, ptr {env}, 1"));
                // Record the aggregate value -> fn index so a later `DynBox` on this
                // closure recovers the compile-time index (env stays runtime).
                self.fn_val_to_idx.insert(b.clone(), *function);
                self.push(*func_ty, b);
            }
            InstructionV2::BuiltinAt { op, aux_ty, source } => {
                self.emit_builtin(*op, *aux_ty, source)?;
            }
            InstructionV2::MakeInterface {
                iface_ty,
                concrete_ty,
                itable_idx,
            } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *concrete_ty);
                // box the concrete value on the heap
                let size = self.ctx.size_of(*concrete_ty).max(1);
                let val_llvm = self.llvm_ty(*concrete_ty)?;
                self.em.decl_malloc();
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {size})"));
                let align = self.ctx.align_of(*concrete_ty);
                self.line(format!("store {val_llvm} {val}, ptr {p}, align {align}"));
                let hdr = match itable_idx {
                    Some(i) => format!("@\"__itab_{i}\""),
                    None => format!("@\"__idesc_{}\"", concrete_ty.0),
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {hdr}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, ptr}} {a}, ptr {p}, 1"));
                self.push(*iface_ty, b);
            }
            InstructionV2::CallInterfaceAt {
                iface_ty,
                method_idx,
                source: _,
            } => {
                let methods = match self.em.table.get(self.em.table.unwrap_named(*iface_ty)) {
                    Some(TypeKind::Interface { methods, .. }) => methods.clone(),
                    _ => unreachable!(),
                };
                let sig = &methods[*method_idx];
                let argc = sig.params.len();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                let (_, iv) = self.pop()?;
                // nil interface check: hdr null OR payload null -> trap
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let hnull = self.v();
                self.line(format!("{hnull} = icmp ne ptr {hdr}, null"));
                let pnull = self.v();
                self.line(format!("{pnull} = icmp ne ptr {payload}, null"));
                let both = self.v();
                self.line(format!("{both} = and i1 {hnull}, {pnull}"));
                self.guard(both, "utiny_rt_trap_nil_iface");
                // method thunk ptr at hdr offset 8 + method_idx * 8
                let off = 8 + (*method_idx as u64) * 8;
                let mp = self.gep_byte_offset(&hdr, off);
                let mfn = self.v();
                self.line(format!("{mfn} = load ptr, ptr {mp}, align 8"));
                // call thunk(payload_ptr, sig_args...) — receiver unwrap happens in the thunk
                let results = sig.results.clone();
                let ret = self.ctx.ret_ty(&results)?;
                let mut arg_text = vec![format!("ptr {payload}")];
                for (t, v) in &args {
                    let lt = self.ctx.ty(*t)?;
                    arg_text.push(format!("{lt} {v}"));
                }
                self.push_call_result(&ret, &results, |rcvr| {
                    if results.is_empty() {
                        format!("call void {mfn}({})", arg_text.join(", "))
                    } else {
                        format!("{rcvr} = call {ret} {mfn}({})", arg_text.join(", "))
                    }
                })?;
            }
            InstructionV2::TypeAssertAt {
                target_ty, checked, ..
            } => {
                let (_src_iface, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let target_resolved = self.ctx.resolved(*target_ty);
                let target_is_iface = matches!(
                    self.em.table.get(target_resolved),
                    Some(TypeKind::Interface { .. })
                );
                if target_is_iface {
                    // lookup (dst_iface, concrete) in registry; empty iface -> idesc
                    let dst_id = target_resolved.0;
                    let methods_empty = matches!(
                        self.em.table.get(target_resolved),
                        Some(TypeKind::Interface { methods, .. }) if methods.is_empty()
                    );
                    self.rt_str_fn("utiny_iface_lookup", "ptr", &["ptr", "i32", "i32"]);
                    let reg = if self.ir.itables.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_registry\"".to_owned()
                    };
                    let found = self.v();
                    self.line(format!(
                        "{found} = call ptr @utiny_iface_lookup(ptr {reg}, i32 {dst_id}, i32 {ct})"
                    ));
                    let new_hdr = if methods_empty {
                        self.rt_str_fn("utiny_iface_idesc", "ptr", &["ptr", "i32"]);
                        let idesc_tab = if self.em.idesc_types.is_empty() {
                            "null".to_owned()
                        } else {
                            "@\"__itab_idescs\"".to_owned()
                        };
                        let h = self.v();
                        self.line(format!(
                            "{h} = call ptr @utiny_iface_idesc(ptr {idesc_tab}, i32 {ct})"
                        ));
                        h
                    } else {
                        found
                    };
                    let okc = self.v();
                    self.line(format!("{okc} = icmp ne ptr {new_hdr}, null"));
                    // VM contract: checked=true -> comma-ok (value+bool, zero+false on miss);
                    // checked=false -> direct assertion (E-VM-TYPE-ASSERT trap on miss).
                    if *checked {
                        self.emit_iface_assert_comma_ok(target_resolved, &new_hdr, &payload, &okc)?;
                    } else {
                        self.guard(okc, "utiny_rt_trap_iface_conv");
                        let a = self.v();
                        self.line(format!(
                            "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
                        ));
                        let b = self.v();
                        self.line(format!(
                            "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
                        ));
                        self.push(target_resolved, b);
                    }
                } else {
                    let want = self.ctx.resolved(*target_ty).0;
                    let okc = self.v();
                    self.line(format!("{okc} = icmp eq i32 {ct}, {want}"));
                    let hdr_ok = self.v();
                    self.line(format!("{hdr_ok} = icmp ne ptr {hdr}, null"));
                    let ok2 = self.v();
                    self.line(format!("{ok2} = and i1 {okc}, {hdr_ok}"));
                    if *checked {
                        self.emit_concrete_assert_comma_ok(target_resolved, &payload, &ok2)?;
                    } else {
                        self.guard(ok2, "utiny_rt_trap_iface_conv");
                        let t_llvm = self.llvm_ty(target_resolved)?;
                        let align = self.ctx.align_of(target_resolved);
                        let loaded = self.v();
                        self.line(format!(
                            "{loaded} = load {t_llvm}, ptr {payload}, align {align}"
                        ));
                        self.push(target_resolved, loaded);
                    }
                }
            }
            InstructionV2::WidenInterface { dst_iface_ty, .. } => {
                let (_src_iface, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let dst_resolved = self.ctx.resolved(*dst_iface_ty);
                let methods_empty = matches!(
                    self.em.table.get(dst_resolved),
                    Some(TypeKind::Interface { methods, .. }) if methods.is_empty()
                );
                let new_hdr = if methods_empty {
                    self.rt_str_fn("utiny_iface_idesc", "ptr", &["ptr", "i32"]);
                    let idesc_tab = if self.em.idesc_types.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_idescs\"".to_owned()
                    };
                    let h = self.v();
                    self.line(format!(
                        "{h} = call ptr @utiny_iface_idesc(ptr {idesc_tab}, i32 {ct})"
                    ));
                    h
                } else {
                    self.rt_str_fn("utiny_iface_lookup", "ptr", &["ptr", "i32", "i32"]);
                    let reg = if self.ir.itables.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_registry\"".to_owned()
                    };
                    let h = self.v();
                    self.line(format!(
                        "{h} = call ptr @utiny_iface_lookup(ptr {reg}, i32 {}, i32 {ct})",
                        dst_resolved.0
                    ));
                    h
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
                ));
                self.push(dst_resolved, b);
            }
            InstructionV2::InterfaceTypeId(_) => {
                let (_, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let z = self.v();
                self.line(format!("{z} = zext i32 {ct} to i64"));
                let r = self.v();
                self.line(format!("{r} = select i1 {isnull}, i64 0, i64 {z}"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::MapMake { map_ty } => {
                let (kind, ksize, vsize) = self.map_kind_info(*map_ty)?;
                self.rt_str_fn("utiny_map_make", "ptr", &["i32", "i32", "i32"]);
                let m = self.v();
                self.line(format!(
                    "{m} = call ptr @utiny_map_make(i32 {kind}, i32 {ksize}, i32 {vsize})"
                ));
                self.push(*map_ty, m);
            }
            InstructionV2::MapGetAt { map_ty, source: _ } => {
                let (key_ty, key) = self.pop()?;
                let (_, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(*map_ty)?;
                let (kty, vty) = self.map_kv_tys(*map_ty)?;
                debug_assert_eq!(key_ty, kty);
                let kptr = self.spill(key_ty, &key)?;
                self.rt_str_fn("utiny_map_get", "{ptr, i1}", &["ptr", "i32", "ptr"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i1}} @utiny_map_get(ptr {m}, i32 {kind}, ptr {kptr})"
                ));
                let vp = self.v();
                self.line(format!("{vp} = extractvalue {{ptr, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{ptr, i1}} {r}, 1"));
                let val_llvm = self.llvm_ty(vty)?;
                let val_align = self.ctx.align_of(vty);
                // a missing key yields a null value pointer: route through a zero page
                // so the comma-ok path never dereferences null
                self.em.decl("@\"__zero_page\" = private unnamed_addr constant [65536 x i8] zeroinitializer, align 16");
                let sp = self.v();
                self.line(format!(
                    "{sp} = select i1 {ok}, ptr {vp}, ptr @\"__zero_page\""
                ));
                let loaded = self.v();
                self.line(format!(
                    "{loaded} = load {val_llvm}, ptr {sp}, align {val_align}"
                ));
                let sel = self.v();
                self.line(format!(
                    "{sel} = select i1 {ok}, {val_llvm} {loaded}, {val_llvm} zeroinitializer"
                ));
                self.push(vty, sel);
                self.push(TypeId(1), ok);
            }
            InstructionV2::MapSetAt { map_ty, source: _ } => {
                let (vty, val) = self.pop()?;
                let (key_ty, key) = self.pop()?;
                let (_, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(*map_ty)?;
                let (kty, vty2) = self.map_kv_tys(*map_ty)?;
                debug_assert_eq!((key_ty, vty), (kty, vty2));
                let kptr = self.spill(key_ty, &key)?;
                let vptr = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_map_set", "void", &["ptr", "i32", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_map_set(ptr {m}, i32 {kind}, ptr {kptr}, ptr {vptr})"
                ));
            }
            InstructionV2::MapDeleteAt { .. } => {
                let (key_ty, key) = self.pop()?;
                let (mty, m) = self.pop()?;
                let (kind, _, _) = self.map_kind_info(mty)?;
                let kptr = self.spill(key_ty, &key)?;
                self.rt_str_fn("utiny_map_delete", "void", &["ptr", "i32", "ptr"]);
                self.line(format!(
                    "call void @utiny_map_delete(ptr {m}, i32 {kind}, ptr {kptr})"
                ));
            }
            InstructionV2::MapLen(map_ty) => {
                let (_, m) = self.pop()?;
                self.rt_str_fn("utiny_map_len", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_map_len(ptr {m})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = map_ty;
            }
            InstructionV2::MapEntriesAt {
                map_ty,
                keys_slice_ty,
                vals_slice_ty,
                source: _,
            } => {
                let (_, m) = self.pop()?;
                let (kty, vty) = self.map_kv_tys(*map_ty)?;
                let (kind, ksize, vsize) = self.map_kind_info(*map_ty)?;
                let _ = kind;
                self.rt_str_fn("utiny_map_len", "i64", &["ptr"]);
                let n = self.v();
                self.line(format!("{n} = call i64 @utiny_map_len(ptr {m})"));
                // allocate key/val backing arrays (max(count,1) * size)
                self.em.decl_malloc();
                let kbytes = self.v();
                self.line(format!("{kbytes} = mul i64 {n}, {ksize}"));
                let ksmax = self.v();
                self.line(format!(
                    "{ksmax} = call i64 @llvm.umax.i64(i64 {kbytes}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let kp = self.v();
                self.line(format!("{kp} = call ptr @malloc(i64 {ksmax})"));
                let vbytes = self.v();
                self.line(format!("{vbytes} = mul i64 {n}, {vsize}"));
                let vsmax = self.v();
                self.line(format!(
                    "{vsmax} = call i64 @llvm.umax.i64(i64 {vbytes}, i64 1)"
                ));
                let vp = self.v();
                self.line(format!("{vp} = call ptr @malloc(i64 {vsmax})"));
                self.rt_str_fn("utiny_map_entries", "i64", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call i64 @utiny_map_entries(ptr {m}, ptr {kp}, ptr {vp})"
                ));
                // build two slice values
                let ks = self.build_slice_value(*keys_slice_ty, &kp, &n, &n)?;
                let vs = self.build_slice_value(*vals_slice_ty, &vp, &n, &n)?;
                self.push(*keys_slice_ty, ks);
                self.push(*vals_slice_ty, vs);
                let _ = (kty, vty);
            }
            InstructionV2::ChanMakeAt { chan_ty, .. } => {
                let (cty, cv) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                let cap = self.widen_i64(cty, &cv)?;
                let esize = self.ctx.size_of(elem).max(1);
                self.rt_str_fn("utiny_chan_make", "ptr", &["i64", "i64"]);
                let ch = self.v();
                self.line(format!(
                    "{ch} = call ptr @utiny_chan_make(i64 {cap}, i64 {esize})"
                ));
                self.push(*chan_ty, ch);
            }
            InstructionV2::ChanSendAt { chan_ty, .. } => {
                let (vty, val) = self.pop()?;
                let (_, ch) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let vptr = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_chan_send", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_chan_send(ptr {ch}, ptr {vptr})"));
            }
            InstructionV2::ChanRecvAt {
                chan_ty, checked, ..
            } => {
                let (_, ch) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let outp = self.v();
                self.line(format!("{outp} = alloca {elem_llvm}, align {align}"));
                let okp = self.v();
                self.line(format!("{okp} = alloca i8, align 1"));
                self.rt_str_fn("utiny_chan_recv", "void", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_chan_recv(ptr {ch}, ptr {outp}, ptr {okp})"
                ));
                let r = self.v();
                self.line(format!("{r} = load {elem_llvm}, ptr {outp}, align {align}"));
                self.push(elem, r);
                if *checked {
                    let ok8 = self.v();
                    self.line(format!("{ok8} = load i8, ptr {okp}, align 1"));
                    let ok1 = self.v();
                    self.line(format!("{ok1} = icmp ne i8 {ok8}, 0"));
                    self.push(TypeId(1), ok1);
                }
            }
            InstructionV2::ChanCloseAt { .. } => {
                let (_, ch) = self.pop()?;
                let c = self.v();
                self.line(format!("{c} = icmp ne ptr {ch}, null"));
                self.guard(c, "utiny_rt_trap_null");
                self.rt_str_fn("utiny_chan_close", "void", &["ptr"]);
                self.line(format!("call void @utiny_chan_close(ptr {ch})"));
            }
            InstructionV2::ChanLen(_) => {
                let (_, ch) = self.pop()?;
                self.rt_str_fn("utiny_chan_len", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_chan_len(ptr {ch})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::ChanCap(_) => {
                let (_, ch) = self.pop()?;
                self.rt_str_fn("utiny_chan_cap", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_chan_cap(ptr {ch})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::SpawnGoroutineDirect { function, .. } => {
                let callee = &self.ir.functions[*function];
                let argc = callee.params.len();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                // pack args into a heap-allocated struct
                let (argp, stub) = self.emit_spawn_stub_direct(*function, &args)?;
                self.em.spawn_stubs.push(stub);
                self.rt_str_fn("utiny_sched_spawn", "void", &["ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_sched_spawn(ptr @\"{}\", ptr {argp})",
                    stub_name_direct(*function)
                ));
            }
            InstructionV2::SpawnGoroutineIndirect { func_ty, .. } => {
                let (params, is_closure) =
                    match self.em.table.get(self.em.table.unwrap_named(*func_ty)) {
                        Some(TypeKind::Func {
                            params, is_closure, ..
                        }) => (params.clone(), *is_closure),
                        _ => unreachable!(),
                    };
                let mut args = Vec::with_capacity(params.len());
                for _ in 0..params.len() {
                    args.push(self.pop()?);
                }
                args.reverse();
                let (_, fval) = self.pop()?;
                let (argp, stub) =
                    self.emit_spawn_stub_indirect(*func_ty, &params, is_closure, &args, &fval)?;
                self.em.spawn_stubs.push(stub);
                self.rt_str_fn("utiny_sched_spawn", "void", &["ptr", "ptr"]);
                let stub_id = self.em.spawn_stubs.len() - 1;
                self.line(format!(
                    "call void @utiny_sched_spawn(ptr @\"__gostart_{stub_id}\", ptr {argp})"
                ));
            }
            InstructionV2::SelectAt {
                cases,
                has_default,
                site_id,
                ..
            } => {
                self.emit_select(cases, *has_default, *site_id)?;
            }
            InstructionV2::DeferPush { .. } => {
                let (_, clo) = self.pop()?;
                let fnp = self.v();
                self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {clo}, 0"));
                let env = self.v();
                self.line(format!("{env} = extractvalue {{ptr, ptr}} {clo}, 1"));
                self.rt_str_fn("utiny_defer_push", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_defer_push(ptr {fnp}, ptr {env})"));
            }
            InstructionV2::DeferRun { .. } => {
                self.rt_str_fn("utiny_defer_run", "void", &[]);
                self.line("call void @utiny_defer_run()");
            }
            InstructionV2::PanicAt { any_ty, .. } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *any_ty);
                let sp = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_panic", "void", &["ptr"]);
                self.line(format!("call void @utiny_panic(ptr {sp})"));
                self.line("unreachable");
            }
            InstructionV2::Recover { any_ty } => {
                let buf = self.v();
                self.line(format!("{buf} = alloca {{ptr, ptr}}, align 8"));
                self.rt_str_fn("utiny_recover", "i8", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i8 @utiny_recover(ptr {buf})"));
                let iv = self.v();
                self.line(format!("{iv} = load {{ptr, ptr}}, ptr {buf}, align 8"));
                self.push(*any_ty, iv);
                let _ = r;
            }
            InstructionV2::TryPush {
                catch_block,
                exc_ty,
            } => {
                self.rt_str_fn("utiny_try_push", "ptr", &["ptr", "i32"]);
                self.em.decl("declare i32 @setjmp(ptr) returns_twice");
                let jb = self.v();
                self.line(format!("{jb} = alloca [1024 x i8], align 16"));
                let t = self.v();
                self.line(format!(
                    "{t} = call ptr @utiny_try_push(ptr {jb}, i32 {})",
                    exc_ty.0
                ));
                let c = self.v();
                self.line(format!("{c} = call i32 @setjmp(ptr {jb}) returns_twice"));
                let isc = self.v();
                self.line(format!("{isc} = icmp eq i32 {c}, 1"));
                self.line(format!(
                    "br i1 {isc}, label %bb{catch_block}, label %trycont{catch_block}"
                ));
                let _ = writeln!(self.out, "trycont{catch_block}:");
                let _ = t;
            }
            InstructionV2::TryPop => {
                self.rt_str_fn("utiny_try_pop", "void", &[]);
                self.line("call void @utiny_try_pop()");
            }
            InstructionV2::ThrowAt { exc_ty, .. } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *exc_ty);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(vty).max(1);
                self.rt_str_fn("utiny_throw", "void", &["i32", "ptr", "i64"]);
                self.line(format!(
                    "call void @utiny_throw(i32 {}, ptr {sp}, i64 {size})",
                    exc_ty.0
                ));
                self.line("unreachable");
            }
            InstructionV2::CatchValue { exc_ty } => {
                let e_llvm = self.llvm_ty(*exc_ty)?;
                let align = self.ctx.align_of(*exc_ty);
                let outp = self.v();
                self.line(format!("{outp} = alloca {e_llvm}, align {align}"));
                self.rt_str_fn("utiny_catch_value", "void", &["ptr", "i32"]);
                self.line(format!(
                    "call void @utiny_catch_value(ptr {outp}, i32 {})",
                    exc_ty.0
                ));
                let r = self.v();
                self.line(format!("{r} = load {e_llvm}, ptr {outp}, align {align}"));
                self.push(*exc_ty, r);
            }
            InstructionV2::RethrowAt { .. } => {
                self.rt_str_fn("utiny_rethrow", "void", &[]);
                self.line("call void @utiny_rethrow()");
                self.line("unreachable");
            }
            InstructionV2::ClearException => {
                self.rt_str_fn("utiny_clear_exception", "void", &[]);
                self.line("call void @utiny_clear_exception()");
            }
            InstructionV2::CleanupPush { .. } => {
                let (_, clo) = self.pop()?;
                let fnp = self.v();
                self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {clo}, 0"));
                let env = self.v();
                self.line(format!("{env} = extractvalue {{ptr, ptr}} {clo}, 1"));
                self.rt_str_fn("utiny_cleanup_push", "void", &["ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_cleanup_push(ptr {fnp}, ptr {env})"
                ));
            }
            InstructionV2::RcNewAt { rc_ty, mutable, .. } => {
                let (vty, val) = self.pop()?;
                let elem = match self.ctx.kind(*rc_ty)? {
                    TypeKind::Rc { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(elem).max(1);
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_rc_new", "ptr", &["ptr", "i64", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_rc_new(ptr {sp}, i64 {size}, i32 {mf})"
                ));
                self.push(*rc_ty, r);
            }
            InstructionV2::RcClone { rc_ty } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_clone", "ptr", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call ptr @utiny_rc_clone(ptr {rc})"));
                self.push(*rc_ty, r);
            }
            InstructionV2::RcDropAt { .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_drop", "void", &["ptr"]);
                self.line(format!("call void @utiny_rc_drop(ptr {rc})"));
            }
            InstructionV2::RcDerefAt { rc_ty, .. } => {
                let (_, rc) = self.pop()?;
                let elem = match self.ctx.kind(*rc_ty)? {
                    TypeKind::Rc { elem } => *elem,
                    _ => unreachable!(),
                };
                let e_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let outp = self.v();
                self.line(format!("{outp} = alloca {e_llvm}, align {align}"));
                self.rt_str_fn("utiny_rc_deref", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_rc_deref(ptr {rc}, ptr {outp})"));
                let r = self.v();
                self.line(format!("{r} = load {e_llvm}, ptr {outp}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::RcAsPtrAt { out_ptr_ty, .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_as_ptr", "ptr", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call ptr @utiny_rc_as_ptr(ptr {rc})"));
                self.push(*out_ptr_ty, r);
            }
            InstructionV2::RcStrongCount { .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_strong_count", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_rc_strong_count(ptr {rc})"));
                let u64_ty = self.find_int_ty(IntWidth::I64, false)?;
                self.push(u64_ty, r);
            }
            InstructionV2::RefCellNewAt { cell_ty, .. } => {
                let (vty, val) = self.pop()?;
                let elem = match self.ctx.kind(*cell_ty)? {
                    TypeKind::RefCell { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(elem).max(1);
                self.rt_str_fn("utiny_refcell_new", "ptr", &["ptr", "i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_refcell_new(ptr {sp}, i64 {size})"
                ));
                self.push(*cell_ty, r);
            }
            InstructionV2::RefCellBorrowAt {
                cell_ty,
                ptr_ty,
                mutable,
                ..
            } => {
                let (_, c) = self.pop()?;
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_refcell_borrow", "ptr", &["ptr", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_refcell_borrow(ptr {c}, i32 {mf})"
                ));
                self.push(*ptr_ty, r);
                let _ = cell_ty;
            }
            InstructionV2::RefCellReleaseAt { mutable, .. } => {
                let (_, c) = self.pop()?;
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_refcell_release", "void", &["ptr", "i32"]);
                self.line(format!(
                    "call void @utiny_refcell_release(ptr {c}, i32 {mf})"
                ));
            }
            InstructionV2::DynBox { from_ty } => {
                self.emit_dyn_box(*from_ty)?;
            }
            InstructionV2::DynUnboxAt { to_ty, source } => {
                self.emit_dyn_unbox(*to_ty, source)?;
            }
            InstructionV2::DynConst { lit } => {
                self.emit_dyn_const(lit)?;
            }
            InstructionV2::DynUnaryAt { op, .. } => {
                use utiny_ir::v2::inst::DynUnaryOp as U;
                let (_, a) = self.pop()?;
                // Result type depends on op (VM `eval_unary` parity): Truthy/TypeTag/
                // Len/ToStr/Repr yield STATIC values; the rest yield DynValue.
                match op {
                    U::Truthy => {
                        self.rt_str_fn("utiny_dyn_truthy_rt", "i32", &["ptr"]);
                        let c = self.v();
                        self.line(format!("{c} = call i32 @utiny_dyn_truthy_rt(ptr {a})"));
                        let r = self.v();
                        self.line(format!("{r} = icmp ne i32 {c}, 0"));
                        self.push(TypeId(1), r);
                    }
                    U::TypeTag => {
                        self.rt_str_fn("utiny_dyn_type_tag", "i32", &["ptr"]);
                        let r = self.v();
                        self.line(format!("{r} = call i32 @utiny_dyn_type_tag(ptr {a})"));
                        let i32_ty = self.find_int_ty(IntWidth::I32, true)?;
                        self.push(i32_ty, r);
                    }
                    U::Len => {
                        self.rt_str_fn("utiny_dyn_len", "i64", &["ptr"]);
                        let r = self.v();
                        self.line(format!("{r} = call i64 @utiny_dyn_len(ptr {a})"));
                        let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                        self.push(i64_ty, r);
                    }
                    U::ToStr | U::Repr => {
                        let repr = if matches!(op, U::Repr) { 1 } else { 0 };
                        // out-param {ptr, i64} string
                        self.rt_str_fn("utiny_dyn_to_str_rt", "void", &["ptr", "i32", "ptr"]);
                        let out = self.v();
                        self.line(format!("{out} = alloca {{ptr, i64}}, align 8"));
                        self.line(format!(
                            "call void @utiny_dyn_to_str_rt(ptr {a}, i32 {repr}, ptr {out})"
                        ));
                        let r = self.v();
                        self.line(format!("{r} = load {{ptr, i64}}, ptr {out}, align 8"));
                        let str_ty = self.find_type_id(TypeKind::String)?;
                        self.push(str_ty, r);
                    }
                    _ => {
                        let dyn_ty = self.dyn_ty()?;
                        self.rt_str_fn("utiny_dyn_unary_dispatch", "ptr", &["i32", "ptr"]);
                        let r = self.v();
                        let code = dyn_unary_opcode(*op);
                        self.line(format!(
                            "{r} = call ptr @utiny_dyn_unary_dispatch(i32 {code}, ptr {a})"
                        ));
                        self.push(dyn_ty, r);
                    }
                }
            }
            InstructionV2::DynBinaryAt { op, .. } => {
                use utiny_ir::v2::inst::DynBinaryOp as B;
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                // Comparison / membership ops yield a STATIC bool (VM `eval_binary`);
                // arithmetic / getitem yield DynValue.
                let is_bool_op = matches!(
                    op,
                    B::Is | B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge | B::Contains
                );
                if is_bool_op {
                    self.rt_str_fn("utiny_dyn_binary_bool", "i32", &["i32", "ptr", "ptr"]);
                    let code = dyn_binary_opcode(*op);
                    let c = self.v();
                    self.line(format!(
                        "{c} = call i32 @utiny_dyn_binary_bool(i32 {code}, ptr {a}, ptr {b})"
                    ));
                    let r = self.v();
                    self.line(format!("{r} = icmp ne i32 {c}, 0"));
                    self.push(TypeId(1), r);
                } else {
                    let dyn_ty = self.dyn_ty()?;
                    self.rt_str_fn("utiny_dyn_binary_dispatch", "ptr", &["i32", "ptr", "ptr"]);
                    let r = self.v();
                    let code = dyn_binary_opcode(*op);
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_binary_dispatch(i32 {code}, ptr {a}, ptr {b})"
                    ));
                    self.push(dyn_ty, r);
                }
            }
            InstructionV2::DynContainerAt { op, arity, .. } => {
                self.emit_dyn_container(*op, *arity)?;
            }
            InstructionV2::ScopeEnter => {
                self.rt_str_fn("utiny_scope_enter", "void", &[]);
                self.line("call void @utiny_scope_enter()");
            }
            InstructionV2::ScopeExit => {
                self.rt_str_fn("utiny_scope_exit", "void", &[]);
                self.line("call void @utiny_scope_exit()");
            }
            InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
                let (variants, size) = match self.ctx.kind(*ty)? {
                    TypeKind::TaggedEnum { variants, .. } => {
                        (variants.clone(), self.ctx.size_of(*ty))
                    }
                    _ => unreachable!(),
                };
                let variant = &variants[*variant_idx];
                let llvm_ty = self.llvm_ty(*ty)?;
                // build: alloca + zero + tag + payload fields packed from offset 4
                let slot = self.v();
                self.line(format!("{slot} = alloca {llvm_ty}, align 8"));
                self.line(format!(
                    "store {llvm_ty} zeroinitializer, ptr {slot}, align 8"
                ));
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                self.line(format!("store i32 {}, ptr {tagp}, align 4", variant.tag));
                let mut vals = Vec::with_capacity(variant.payload.len());
                for _ in &variant.payload {
                    vals.push(self.pop()?);
                }
                vals.reverse();
                let mut off = 4_u64;
                for ((pty, pv), fty) in vals.iter().zip(&variant.payload) {
                    debug_assert_eq!(pty, fty);
                    let f_llvm = self.llvm_ty(*fty)?;
                    let gp = self.v();
                    self.line(format!("{gp} = getelementptr i8, ptr {slot}, i64 {off}"));
                    let align = self.ctx.align_of(*fty);
                    self.line(format!("store {f_llvm} {pv}, ptr {gp}, align {align}"));
                    off += self.ctx.size_of(*fty).max(1);
                }
                let r = self.v();
                self.line(format!("{r} = load {llvm_ty}, ptr {slot}, align 8"));
                self.push(*ty, r);
                let _ = size;
            }
            InstructionV2::TaggedEnumTag { ty } => {
                let (_, e) = self.pop()?;
                let slot = self.spill(*ty, &e)?;
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                let r = self.v();
                self.line(format!("{r} = load i32, ptr {tagp}, align 4"));
                let u32_ty = self.find_int_ty(IntWidth::I32, false)?;
                self.push(u32_ty, r);
            }
            InstructionV2::TaggedEnumPayloadAt {
                ty,
                variant_idx,
                field_idx,
                ..
            } => {
                let (_, e) = self.pop()?;
                let variants = match self.ctx.kind(*ty)? {
                    TypeKind::TaggedEnum { variants, .. } => variants.clone(),
                    _ => unreachable!(),
                };
                let variant = &variants[*variant_idx];
                let fty = variant.payload[*field_idx];
                let slot = self.spill(*ty, &e)?;
                // runtime tag check (E-VM-ENUM-TAG on mismatch)
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                let tag = self.v();
                self.line(format!("{tag} = load i32, ptr {tagp}, align 4"));
                let okc = self.v();
                self.line(format!("{okc} = icmp eq i32 {tag}, {}", variant.tag));
                self.guard(okc, "utiny_rt_trap_enum_tag");
                let off = 4_u64
                    + variant
                        .payload
                        .iter()
                        .take(*field_idx)
                        .map(|&p| self.ctx.size_of(p).max(1))
                        .sum::<u64>();
                let gp = self.v();
                self.line(format!("{gp} = getelementptr i8, ptr {slot}, i64 {off}"));
                let f_llvm = self.llvm_ty(fty)?;
                let align = self.ctx.align_of(fty);
                let r = self.v();
                self.line(format!("{r} = load {f_llvm}, ptr {gp}, align {align}"));
                self.push(fty, r);
            } // NOTE (M3-d complete): every `InstructionV2` variant is lowered above,
              // so this match is intentionally exhaustive with no catch-all — adding a
              // future variant without a lowering arm is a compile-time error (TDD net).
        }
        Ok(())
    }
}
